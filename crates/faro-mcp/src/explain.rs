use crate::json::Json;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorExplanation {
    pub code: &'static str,
    pub category: &'static str,
    pub title: &'static str,
    pub rule: &'static str,
    pub bad_example: &'static str,
    pub good_example: &'static str,
}

impl ErrorExplanation {
    pub fn to_json(&self) -> Json {
        Json::obj([
            ("code", Json::Str(self.code.to_string())),
            ("category", Json::Str(self.category.to_string())),
            ("title", Json::Str(self.title.to_string())),
            ("rule", Json::Str(self.rule.to_string())),
            ("bad_example", Json::Str(self.bad_example.to_string())),
            ("good_example", Json::Str(self.good_example.to_string())),
        ])
    }
}

const EXPLANATIONS: &[ErrorExplanation] = &[
    // --- Lexer (5) ---
    ErrorExplanation {
        code: "E_LEX_INVALID_CHAR",
        category: "Lexer",
        title: "Invalid character literal",
        rule: "Character literals must contain exactly one valid scalar character (or escape sequence) enclosed in single quotes `'...'`. Lifetime syntax like `'a` is invalid in Faro.",
        bad_example: "let c = 'ab'",
        good_example: "let c = 'a'",
    },
    ErrorExplanation {
        code: "E_LEX_INVALID_INT",
        category: "Lexer",
        title: "Invalid integer literal",
        rule: "Integer literals must have valid digits for their base (`0x` hex, `0b` binary, `0o` octal, or decimal) without invalid suffixes or trailing empty prefixes.",
        bad_example: "let x = 0x",
        good_example: "let x = 0x20",
    },
    ErrorExplanation {
        code: "E_LEX_UNEXPECTED_CHAR",
        category: "Lexer",
        title: "Unexpected source character",
        rule: "Source files may only contain valid Faro tokens and UTF-8 comments/strings; stray sigils or unrecognized punctuation (such as `$` or `~`) are rejected by the lexer.",
        bad_example: "let x = $1",
        good_example: "let x = 1",
    },
    ErrorExplanation {
        code: "E_LEX_UNTERMINATED_COMMENT",
        category: "Lexer",
        title: "Unterminated block comment",
        rule: "Every block comment opened with `/*` must be closed with a matching `*/` (Faro supports nested `/* ... */` comments) before end of file.",
        bad_example: "/* unclosed comment\npub fn main() {}",
        good_example: "/* closed comment */\npub fn main() {}",
    },
    ErrorExplanation {
        code: "E_LEX_UNTERMINATED_STRING",
        category: "Lexer",
        title: "Unterminated string literal",
        rule: "Every string literal opened with `\"` must be closed with `\"` before end of file, with internal quotes escaped as `\\\"`.",
        bad_example: "let s = \"hello",
        good_example: "let s = \"hello\"",
    },

    // --- Syntax (1) ---
    ErrorExplanation {
        code: "E_SYNTAX",
        category: "Syntax",
        title: "Syntax error",
        rule: "Input failed to parse under Faro's LL(1) canonical grammar. Check statement boundaries (newline or `;`), matched delimiters, parameter types, and Faro construct forms (e.g., parenthesize `fn(...) -> T` return types).",
        bad_example: "pub fn make() -> fn(u32) -> u32 { return |x| x }",
        good_example: "pub fn make() -> (fn(u32) -> u32) { return |x| x }",
    },

    // --- Rustisms (10) ---
    ErrorExplanation {
        code: "E_RUSTISM_AS_CAST",
        category: "Rustisms",
        title: "Forbidden `as` cast",
        rule: "Faro forbids implicit conversions and `as` casts. Use explicit typed conversion methods such as `u64.from_u32(x)` or `usize.from_u32(x)`.",
        bad_example: "let y: u64 = x as u64",
        good_example: "let y: u64 = u64.from_u32(x)",
    },
    ErrorExplanation {
        code: "E_RUSTISM_ASYNC_FN",
        category: "Rustisms",
        title: "Forbidden `async fn` keyword",
        rule: "Faro has no `async` keyword. Declare asynchronous functions using `uses [Async]` and invoke them with immediate `.await`.",
        bad_example: "pub async fn fetch() -> u64 { return 1 }",
        good_example: "pub fn fetch() -> u64 uses [Async] { return 1 }",
    },
    ErrorExplanation {
        code: "E_RUSTISM_BRACE_STRUCT",
        category: "Rustisms",
        title: "Forbidden brace struct literal",
        rule: "Faro constructs structs with call syntax and named arguments `Type(field: value)`, never `Type { field: value }`.",
        bad_example: "let p = Point { x: 1, y: 2 }",
        good_example: "let p = Point(x: 1, y: 2)",
    },
    ErrorExplanation {
        code: "E_RUSTISM_DEREF",
        category: "Rustisms",
        title: "Forbidden prefix `*` dereference",
        rule: "Faro borrows and `Ref<T>`/`MutRef<T>` views do not use prefix `*` dereferencing; read fields or assign through the value/ref directly.",
        bad_example: "let v = *r",
        good_example: "let v = r",
    },
    ErrorExplanation {
        code: "E_RUSTISM_DOUBLE_COLON",
        category: "Rustisms",
        title: "Forbidden `::` path separator",
        rule: "Faro uses `.` everywhere for module paths, associated functions, and enum variants — never `::`.",
        bad_example: "let v: Vec<u8> = Vec::new()",
        good_example: "let v: Vec<u8> = Vec.new()",
    },
    ErrorExplanation {
        code: "E_RUSTISM_DYN_IMPL_TRAIT",
        category: "Rustisms",
        title: "Forbidden `dyn Trait` or `impl Trait`",
        rule: "Faro has no `dyn Trait` or `impl Trait` types. Use explicit generic bounds `<T: Trait>`, sum `enum`s, or `cap` abstractions.",
        bad_example: "pub fn draw(item: dyn Drawable) {}",
        good_example: "pub fn draw<T: Drawable>(item: T) {}",
    },
    ErrorExplanation {
        code: "E_RUSTISM_LIFETIME",
        category: "Rustisms",
        title: "Forbidden lifetime annotation",
        rule: "Faro has zero lifetime annotations (`'a`, `&'a T`). Use second-class `view struct`, `str`, `Slice<T>`, or `Ref<T>` instead.",
        bad_example: "pub view struct Token<'a> { text: str }",
        good_example: "pub view struct Token { text: str }",
    },
    ErrorExplanation {
        code: "E_RUSTISM_MACRO",
        category: "Rustisms",
        title: "Forbidden macro invocation",
        rule: "Faro has no macros (`name!(...)`). Use normal functions such as `String.fmt(...)`, `Vec.new()`, and `assert(...)`.",
        bad_example: "let msg = format!(\"id={}\", id)",
        good_example: "let msg = String.fmt(\"id={}\", [id.to_string()])",
    },
    ErrorExplanation {
        code: "E_RUSTISM_REF_BORROW",
        category: "Rustisms",
        title: "Forbidden `&` / `&mut` borrow syntax",
        rule: "Faro borrows read-only by default without `&`, and uses `inout` (both on the parameter and at call sites) instead of `&mut`.",
        bad_example: "pub fn bump(x: &mut u32) { *x = *x + 1 }",
        good_example: "pub fn bump(inout x: u32) { x = x + 1 }",
    },
    ErrorExplanation {
        code: "E_RUSTISM_TURBOFISH",
        category: "Rustisms",
        title: "Forbidden turbofish `::<T>` in expressions",
        rule: "Faro forbids explicit generic arguments in expression position (`::<T>`). Annotate the target binding or return type instead.",
        bad_example: "let v = Vec::<u32>.new()",
        good_example: "let v: Vec<u32> = Vec.new()",
    },

    // --- Symbols & Visibility (14) ---
    ErrorExplanation {
        code: "E_DUPLICATE_DEF",
        category: "Symbols & Visibility",
        title: "Duplicate item or parameter definition",
        rule: "Each top-level struct, enum, function, or parameter name within a scope/module must be defined only once.",
        bad_example: "pub struct Item { id: u32 }\npub struct Item { id: u64 }",
        good_example: "pub struct Item { id: u32 }\npub struct LongItem { id: u64 }",
    },
    ErrorExplanation {
        code: "E_DUPLICATE_FIELD",
        category: "Symbols & Visibility",
        title: "Duplicate field in struct literal",
        rule: "A struct constructor call `Type(field: val, ...)` may specify each field at most once.",
        bad_example: "let p = Point(x: 1, x: 2)",
        good_example: "let p = Point(x: 1, y: 2)",
    },
    ErrorExplanation {
        code: "E_PRIVATE_FIELD",
        category: "Symbols & Visibility",
        title: "Access to private struct field",
        rule: "Struct fields without `pub` are private to their defining module. Cross-module callers must access state through `pub` methods.",
        bad_example: "// in another module:\nlet x = point.secret_x",
        good_example: "// in another module:\nlet x = point.get_x()",
    },
    ErrorExplanation {
        code: "E_PRIVATE_FN_USES",
        category: "Symbols & Visibility",
        title: "Private function declared `uses [...]`",
        rule: "Private functions must omit `uses [...]` clauses; their required capabilities are inferred by the compiler within the module. Only `pub fn` declares `uses [...]`.",
        bad_example: "fn helper() -> Vec<u8> uses [Alloc] { return Vec.new() }",
        good_example: "fn helper() -> Vec<u8> { return Vec.new() }",
    },
    ErrorExplanation {
        code: "E_PUB_FIELD_READONLY",
        category: "Symbols & Visibility",
        title: "Mutation of `pub` field outside defining module",
        rule: "In Faro, `pub` struct fields are readable everywhere but read-only outside their defining module; cross-module mutation must go through methods taking `inout self`.",
        bad_example: "// outside defining module:\nacc.balance = 100",
        good_example: "// outside defining module:\nacc.set_balance(100)",
    },
    ErrorExplanation {
        code: "E_RESERVED_NAME_SHADOWED",
        category: "Symbols & Visibility",
        title: "Predeclared reserved name shadowed",
        rule: "Global predeclared names (`Some`, `None`, `Ok`, `Err`, `assert`, `size_of`, `align_of`, `Self`) and contract names (`old`, `forall`, `exists`, `result`, `err` inside contracts) cannot be shadowed.",
        bad_example: "pub fn size_of() -> usize { return 0 }",
        good_example: "pub fn custom_size() -> usize { return 0 }",
    },
    ErrorExplanation {
        code: "E_STRUCT_PRIVATE_FIELD",
        category: "Symbols & Visibility",
        title: "Constructing struct with private fields outside module",
        rule: "A struct containing private fields cannot be directly constructed outside its defining module; expose a `pub fn new(...)` constructor instead.",
        bad_example: "// outside module where `Account.balance` is private:\nlet a = Account(id: 1, balance: 0)",
        good_example: "// outside module:\nlet a = Account.new(1)",
    },
    ErrorExplanation {
        code: "E_UNKNOWN_ARG",
        category: "Symbols & Visibility",
        title: "Unknown named argument or struct field",
        rule: "Named arguments in function calls and struct constructors must match an existing parameter or field name.",
        bad_example: "let p = Point(x: 1, z: 2)",
        good_example: "let p = Point(x: 1, y: 2)",
    },
    ErrorExplanation {
        code: "E_UNKNOWN_ATTR",
        category: "Symbols & Visibility",
        title: "Unknown attribute",
        rule: "Faro uses a closed set of attributes: `@packed`, `@align`, `@repr`, `@section`, `@export`, `@interrupt`, `@panic_handler`, `@verify`, `@test`.",
        bad_example: "@derive(Debug)\npub struct Point { x: i32, y: i32 }",
        good_example: "@repr(C)\npub struct Point { x: i32, y: i32 }",
    },
    ErrorExplanation {
        code: "E_UNKNOWN_FIELD",
        category: "Symbols & Visibility",
        title: "Field does not exist on struct",
        rule: "Field access `expr.field` must refer to a field declared on the receiver struct type.",
        bad_example: "let z = point.z",
        good_example: "let x = point.x",
    },
    ErrorExplanation {
        code: "E_UNKNOWN_METHOD",
        category: "Symbols & Visibility",
        title: "Method or capability operation not found",
        rule: "Method calls `recv.method(...)` and static/cap calls `Type.method(...)` or `Cap.op(...)` must refer to an existing method or capability operation.",
        bad_example: "let v2 = v.clone()",
        good_example: "let v2 = v.copy()",
    },
    ErrorExplanation {
        code: "E_UNKNOWN_TYPE",
        category: "Symbols & Visibility",
        title: "Unresolved type name",
        rule: "Every type annotation must refer to a primitive, built-in generic, or declared `struct`, `enum`, `trait`, `type`, or in-scope generic type parameter.",
        bad_example: "let x: HashMap<u32, u32> = Map.new()",
        good_example: "let x: Map<u32, u32> = Map.new()",
    },
    ErrorExplanation {
        code: "E_UNKNOWN_VARIANT",
        category: "Symbols & Visibility",
        title: "Unknown enum variant",
        rule: "Variant constructors and `match` patterns (`Enum.Variant` or `Some`/`None`/`Ok`/`Err`) must name a variant declared on that enum.",
        bad_example: "let c = Color.Purple",
        good_example: "let c = Color.Red",
    },
    ErrorExplanation {
        code: "E_UNRESOLVED_NAME",
        category: "Symbols & Visibility",
        title: "Unresolved identifier",
        rule: "Every variable, function, module, or capability name referenced in an expression must be bound in local scope or declared in the program/prelude.",
        bad_example: "return missing_var + 1",
        good_example: "let val = 1\nreturn val + 1",
    },

    // --- Types, Value Forms & MMIO (16) ---
    ErrorExplanation {
        code: "E_ARITY_MISMATCH",
        category: "Types, Value Forms & MMIO",
        title: "Wrong number of arguments, fields, or type arguments",
        rule: "Function calls, method calls, enum payloads, struct constructors, and generic type applications must supply the exact expected number of arguments.",
        bad_example: "let p = Point(x: 1)",
        good_example: "let p = Point(x: 1, y: 2)",
    },
    ErrorExplanation {
        code: "E_IMMUTABLE_REF_WRITE",
        category: "Types, Value Forms & MMIO",
        title: "Write through immutable `Ref<T>` or `Slice<T>`",
        rule: "`Ref<T>` and `Slice<T>` are read-only views. Writing fields through `Ref<T>` or elements through `Slice<T>` is forbidden; obtain a `MutRef<T>` or `MutSlice<T>` via `inout` instead.",
        bad_example: "let r: Ref<Acc> = v.at(0)\nr.balance = 10",
        good_example: "let r: MutRef<Acc> = v.at_mut(0)\nr.balance = 10",
    },
    ErrorExplanation {
        code: "E_MATCH_NON_EXHAUSTIVE",
        category: "Types, Value Forms & MMIO",
        title: "Non-exhaustive `match` expression",
        rule: "`match` must cover every variant of an `enum` (or `bool`/`Result`) or include a wildcard `_ => ...` arm.",
        bad_example: "match opt {\n    Some(v) => v,\n}",
        good_example: "match opt {\n    Some(v) => v,\n    None => 0,\n}",
    },
    ErrorExplanation {
        code: "E_MMIO_NON_VOLATILE",
        category: "Types, Value Forms & MMIO",
        title: "Non-`Volatile` field accessed through `Mmio<T>`",
        rule: "On an `Mmio<T>` register struct, fields that are not `Volatile<U>` represent reserved padding and cannot be read or written directly.",
        bad_example: "@repr(C)\npub struct Regs { pub reserved: u32 }\npub fn read_reg(mmio: Mmio<Regs>) -> u32 { return mmio.reserved }",
        good_example: "@repr(C)\npub struct Regs { pub ctrl: Volatile<u32> }\npub fn read_reg(mmio: Mmio<Regs>) -> u32 uses [Hardware] { return mmio.ctrl.read() }",
    },
    ErrorExplanation {
        code: "E_MMIO_NOT_REPR_C",
        category: "Types, Value Forms & MMIO",
        title: "`Mmio<T>` requires `@repr(C)`",
        rule: "Any register layout struct wrapped in `Mmio<T>` must carry `@repr(C)` so hardware field offsets are guaranteed.",
        bad_example: "pub struct Regs { pub ctrl: Volatile<u32> }\npub fn map_regs() -> Mmio<Regs> uses [Hardware] { unsafe { return Hardware.map(0x1000) } }",
        good_example: "@repr(C)\npub struct Regs { pub ctrl: Volatile<u32> }\npub fn map_regs() -> Mmio<Regs> uses [Hardware] { unsafe { return Hardware.map(0x1000) } }",
    },
    ErrorExplanation {
        code: "E_NO_OP_OVERLOAD",
        category: "Types, Value Forms & MMIO",
        title: "Unsupported operator for operand types",
        rule: "Faro has no user-defined operator overloading. Arithmetic, bitwise, and comparison operators only apply to compatible built-in types (for strings, use `String.fmt` or `String.concat`).",
        bad_example: "let s = a + b",
        good_example: "let s = String.concat([a.as_str(), b.as_str()])",
    },
    ErrorExplanation {
        code: "E_NO_STRUCTURAL_EQ",
        category: "Types, Value Forms & MMIO",
        title: "Type does not support `==` / `!=` equality",
        rule: "Structural equality `==` / `!=` is rejected on floats (`f32`/`f64`), closures/fn types, `unique` types, `MutRef`/`MutSlice`, `Atomic`, `Mmio`, and `View`.",
        bad_example: "if a == b { return true } // where a, b: f64",
        good_example: "if (a - b) < 0.0001 && (b - a) < 0.0001 { return true }",
    },
    ErrorExplanation {
        code: "E_NOT_CALLABLE",
        category: "Types, Value Forms & MMIO",
        title: "Value is not callable",
        rule: "Only functions, closures (`fn(...) -> T`), and enum/struct constructors can be invoked with `(...)`.",
        bad_example: "let x = 5\nlet y = x(1)",
        good_example: "let f: fn(u32) -> u32 = |n| n + 1\nlet y = f(5)",
    },
    ErrorExplanation {
        code: "E_NOT_INDEXABLE",
        category: "Types, Value Forms & MMIO",
        title: "Type does not support `[...]` indexing",
        rule: "Indexing `x[i]` requires an indexable container (`Slice<T>`, `MutSlice<T>`, `Vec<T>`, `Map<K, V>`, fixed array `[T; N]`, or `str` with `usize` index).",
        bad_example: "let x = 42\nlet b = x[0]",
        good_example: "let xs: [u32; 2] = [42, 7]\nlet b = xs[0]",
    },
    ErrorExplanation {
        code: "E_NOT_ITERABLE",
        category: "Types, Value Forms & MMIO",
        title: "Type is not iterable in `for` loop",
        rule: "`for x in expr` requires a `Range` (`0..n`), `Vec<T>`, `Slice<T>`, `MutSlice<T>`, or fixed array `[T; N]`.",
        bad_example: "for x in 10 { }",
        good_example: "for x in 0..10 { }",
    },
    ErrorExplanation {
        code: "E_RECURSIVE_TYPE",
        category: "Types, Value Forms & MMIO",
        title: "Recursive value struct has infinite size",
        rule: "Value structs cannot contain themselves directly or mutually by value. Use `Store<T>` + `Handle<T>` for mutable graphs, or `Shared<T>` for immutable trees.",
        bad_example: "pub struct Node { next: Option<Node> }",
        good_example: "pub struct Node { next: Option<Handle<Node>> }",
    },
    ErrorExplanation {
        code: "E_SHARED_NOT_IMMUTABLE",
        category: "Types, Value Forms & MMIO",
        title: "`Shared<T>` requires deeply immutable `T`",
        rule: "`Shared<T>` forbids `unique`, `view`, `Atomic`, or mutable interior types inside `T` so reference cycles and data races are impossible.",
        bad_example: "let s = Shared.new(Atomic.new(0))",
        good_example: "let s = Shared.new(0)",
    },
    ErrorExplanation {
        code: "E_STATIC_SHARED_FORBIDDEN",
        category: "Types, Value Forms & MMIO",
        title: "`static` item cannot store `Shared` or heap values",
        rule: "`static` globals may only hold `trivial` or `Atomic` / non-heap values; `Shared<T>`, `String`, `Vec<T>`, `Map<K, V>`, and `Store<T>` are forbidden in `static`.",
        bad_example: "static NAME: String = \"faro\"",
        good_example: "static NAME: static str = \"faro\"",
    },
    ErrorExplanation {
        code: "E_TYPE_MISMATCH",
        category: "Types, Value Forms & MMIO",
        title: "Type mismatch",
        rule: "Expression, binding, argument, field, or return type does not match the expected type. Faro never performs implicit numeric or value conversions.",
        bad_example: "let a: u32 = 1\nlet x: u64 = a",
        good_example: "let a: u32 = 1\nlet x: u64 = u64.from_u32(a)",
    },
    ErrorExplanation {
        code: "E_UNIQUE_IN_NON_UNIQUE",
        category: "Types, Value Forms & MMIO",
        title: "`unique` field in non-`unique` struct",
        rule: "Any struct containing a `unique` field (such as `Mmio<T>` or another `unique struct`) must itself be declared `unique struct`.",
        bad_example: "pub struct Driver { regs: Mmio<Regs> }",
        good_example: "pub unique struct Driver { regs: Mmio<Regs> }",
    },
    ErrorExplanation {
        code: "E_VIEW_IN_NON_VIEW",
        category: "Types, Value Forms & MMIO",
        title: "View type stored in non-`view` container",
        rule: "Second-class views (`str`, `Slice<T>`, `MutSlice<T>`, `Ref<T>`, `MutRef<T>`, `view struct`) cannot be stored inside regular structs, enums, `Vec<T>`, `Map<K, V>`, `Store<T>`, or `Shared<T>`. Use `view struct` or owned types (`String`, `static str`).",
        bad_example: "pub struct Token { text: str }",
        good_example: "pub view struct Token { text: str }",
    },

    // --- Errors & Contracts (10) ---
    ErrorExplanation {
        code: "E_CONTRACT_IMPURE",
        category: "Errors & Contracts",
        title: "Impure expression inside contract or invariant",
        rule: "`contract { require ... ensure ... onfail ... }`, `invariant`, and `decreases` expressions must be pure: no mutations, capability calls, `fail`, or loops.",
        bad_example: "contract { require log_and_check(x) }",
        good_example: "contract { require x > 0 }",
    },
    ErrorExplanation {
        code: "E_CONTRACT_NOT_BOOL",
        category: "Errors & Contracts",
        title: "Contract predicate does not evaluate to `bool`",
        rule: "`require`, `ensure`, `onfail`, and `invariant` clauses must evaluate to `bool`.",
        bad_example: "contract { require x }",
        good_example: "contract { require x > 0 }",
    },
    ErrorExplanation {
        code: "E_DECREASES_NOT_INT",
        category: "Errors & Contracts",
        title: "`decreases` measure is not an integer",
        rule: "Loop/termination `decreases expr` clauses must have an integer type.",
        bad_example: "while cond invariant true decreases flag { }",
        good_example: "while n > 0 invariant true decreases n { n = n - 1 }",
    },
    ErrorExplanation {
        code: "E_ERROR_NOT_ENUM",
        category: "Errors & Contracts",
        title: "Error set member is not an `enum`",
        rule: "Every error type in a fallible signature `-> T ! E1 | E2` must be a declared `enum`.",
        bad_example: "pub struct BadErr { msg: String }\npub fn f() -> u32 ! BadErr { return 0 }",
        good_example: "pub enum GoodErr { Invalid }\npub fn f() -> u32 ! GoodErr { return 0 }",
    },
    ErrorExplanation {
        code: "E_ERROR_NOT_SUBSET",
        category: "Errors & Contracts",
        title: "Propagated error not in caller's error set",
        rule: "Using `?` requires every error variant in the callee's error set `! E...` to appear in the caller's declared error set (no implicit error conversion).",
        bad_example: "pub fn caller() -> u64 ! AppErr { return parse()? } // parse fails with ParseErr",
        good_example: "pub fn caller() -> u64 ! AppErr | ParseErr { return parse()? }",
    },
    ErrorExplanation {
        code: "E_OLD_OUTSIDE_POSTCONDITION",
        category: "Errors & Contracts",
        title: "`old(...)` used outside `ensure` or `onfail`",
        rule: "`old(expr)` captures the pre-call value of an implicitly copyable expression and is only valid inside `ensure` and `onfail` contract clauses.",
        bad_example: "contract { require old(x) > 0 }",
        good_example: "contract { ensure result > old(x) }",
    },
    ErrorExplanation {
        code: "E_QUANTIFIER_OUTSIDE_CONTRACT",
        category: "Errors & Contracts",
        title: "`forall` / `exists` used outside contract",
        rule: "Quantifiers `forall(range, |i| pred)` and `exists(range, |i| pred)` are specification-only forms allowed exclusively inside contracts and invariants.",
        bad_example: "let ok = forall(0..xs.len(), |i| xs[i] > 0)",
        good_example: "contract { ensure forall(0..xs.len(), |i| xs[i] > 0) }",
    },
    ErrorExplanation {
        code: "E_TRY_ON_INFALLIBLE",
        category: "Errors & Contracts",
        title: "`?` applied to infallible expression",
        rule: "The `?` propagation operator can only be applied to a fallible call whose return type declares `! E`.",
        bad_example: "let n = pure_fn()?",
        good_example: "let n = pure_fn()",
    },
    ErrorExplanation {
        code: "E_UNDECLARED_ERROR",
        category: "Errors & Contracts",
        title: "`fail` error type not in function's `!` error set",
        rule: "`fail err_val` is only allowed when `err_val`'s enum type is declared in the enclosing function's `-> T ! E...` error set.",
        bad_example: "pub fn f() -> u64 { fail ParseErr.Empty }",
        good_example: "pub fn f() -> u64 ! ParseErr { fail ParseErr.Empty }",
    },
    ErrorExplanation {
        code: "E_UNHANDLED_ERROR",
        category: "Errors & Contracts",
        title: "Fallible call result not handled",
        rule: "A call returning `T ! E` must be handled immediately with `?`, `match call() { Ok(v) => ..., Err(e) => ... }`, or `onfail`.",
        bad_example: "let n = parse(input)",
        good_example: "let n = parse(input)?",
    },

    // --- Capabilities, Unsafe & Async (7) ---
    ErrorExplanation {
        code: "E_ASYNC_NOT_AWAITED",
        category: "Capabilities, Unsafe & Async",
        title: "`Async` call missing immediate `.await`",
        rule: "Futures are not first-class values in Faro; every call requiring `Async` must be awaited immediately with `.await` (e.g., `fetch().await` or `fetch().await?`).",
        bad_example: "let fut = fetch_data()",
        good_example: "let data = fetch_data().await?",
    },
    ErrorExplanation {
        code: "E_AWAIT_NON_ASYNC",
        category: "Capabilities, Unsafe & Async",
        title: "`.await` applied to non-`Async` expression",
        rule: "`.await` may only be applied to a call whose signature requires the `Async` capability.",
        bad_example: "let x = sync_add(1, 2).await",
        good_example: "let x = sync_add(1, 2)",
    },
    ErrorExplanation {
        code: "E_CAP_MISSING",
        category: "Capabilities, Unsafe & Async",
        title: "Required capability not available in caller",
        rule: "Calling an operation or function with `uses [C]` requires `C` to be declared in the caller's `uses [...]` (for `pub fn`), bound via `with { C: ... }`, or propagated within the same module.",
        bad_example: "pub fn build() -> Vec<u8> { return Vec.new() }",
        good_example: "pub fn build() -> Vec<u8> uses [Alloc] { return Vec.new() }",
    },
    ErrorExplanation {
        code: "E_ROOT_CAP_DISALLOWED",
        category: "Capabilities, Unsafe & Async",
        title: "Root capability not allowed on entry point",
        rule: "Entry points have fixed allowed root capabilities: `main` gets `[Alloc, Async, Clock, Fs, Net, Ui, Global, RawMem, Ffi]`, `@test` gets `[Alloc, Async, Global, Hardware, Ui]`, and bare-metal `@export`/`@interrupt`/`@panic_handler` get `[Hardware, Global, RawMem, Ffi]`. Other capabilities (such as `Hardware` in `main`, or `Clock` in `@test`) must be bound via `with { Cap: ... }`.",
        bad_example: "@test\npub fn t() uses [Clock] { let _ = Clock.now() }",
        good_example: "@test\npub fn t() { with { Clock: fake_clock } { let _ = Clock.now() } }",
    },
    ErrorExplanation {
        code: "E_STRUCTURAL_CAP_WITH",
        category: "Capabilities, Unsafe & Async",
        title: "Structural capability cannot be bound with `with`",
        rule: "`Async` can never be bound with `with { ... }`, and `Alloc` can only be bound with `with` inside bare-metal entry functions (`@export`, `@interrupt`, `@panic_handler`). Both must otherwise propagate in `uses [...]`.",
        bad_example: "pub fn run() { with { Async: my_async } { work().await } }",
        good_example: "pub fn run() uses [Async] { work().await }",
    },
    ErrorExplanation {
        code: "E_UNSAFE_REQUIRED",
        category: "Capabilities, Unsafe & Async",
        title: "Privileged operation requires `unsafe { ... }`",
        rule: "Raw pointer/memory, inline asm, `@export`/`@interrupt`, and FFI/privileged operations (`Hardware.map`, `Hardware.asm`, `Ptr`/`MutPtr` deref, `extern`) require an explicit `unsafe { ... }` block in addition to their capability.",
        bad_example: "pub fn map_dev() -> Mmio<Regs> uses [Hardware] { return Hardware.map(0x1000) }",
        good_example: "pub fn map_dev() -> Mmio<Regs> uses [Hardware] { unsafe { return Hardware.map(0x1000) } }",
    },
    ErrorExplanation {
        code: "E_WITH_INOUT_REQUIRED",
        category: "Capabilities, Unsafe & Async",
        title: "`with` binding must use `inout` for mutable capability",
        rule: "If a capability declares any `inout self` operation (such as `Ui`), binding a local value to it in `with` must use `with { Cap: inout val }`.",
        bad_example: "with { Ui: fake_ui } { render() }",
        good_example: "with { Ui: inout fake_ui } { render() }",
    },

    // --- Ownership, Exclusivity, Views & Linearity (15) ---
    ErrorExplanation {
        code: "E_BORROWED_BY_VIEW",
        category: "Ownership, Exclusivity, Views & Linearity",
        title: "Cannot mutate or move value while borrowed by a live view",
        rule: "While a local view (`str`, `Slice<T>`, `Ref<T>`, `MutRef<T>`, `view struct`) derived from a binding is still live, the underlying owner cannot be mutated, passed `inout`, or moved.",
        bad_example: "let s = v.as_slice()\nv.push(1)\nlet n = s.len()",
        good_example: "let n = v.as_slice().len()\nv.push(1)",
    },
    ErrorExplanation {
        code: "E_DISCARD_INVALID",
        category: "Ownership, Exclusivity, Views & Linearity",
        title: "Invalid `discard` method signature on `unique` struct",
        rule: "`fn discard(take self)` on a `unique struct` must take only `take self`, return `()`, declare no `! E` error set, and not require `Async`.",
        bad_example: "impl HandleRes {\n    pub fn discard(take self) -> bool ! Err { return true }\n}",
        good_example: "impl HandleRes {\n    pub fn discard(take self) {}\n}",
    },
    ErrorExplanation {
        code: "E_ESCAPING_CLOSURE_BORROW",
        category: "Ownership, Exclusivity, Views & Linearity",
        title: "Escaping closure cannot capture borrow or view",
        rule: "Escaping closures (`take f: fn(...)`, stored or returned closures) cannot capture borrows or views (`str`, `Slice<T>`, `Ref<T>`, etc.). Capture `trivial`, `shared`, or moved `owned` values instead.",
        bad_example: "let s: str = text.as_str()\nui.button(\"Go\", || log(s))",
        good_example: "let s: String = text.as_str().to_string()\nui.button(\"Go\", || log(s.as_str()))",
    },
    ErrorExplanation {
        code: "E_EXCLUSIVITY_CONFLICT",
        category: "Ownership, Exclusivity, Views & Linearity",
        title: "Overlapping exclusive `inout` borrow",
        rule: "An `inout` borrow requires exclusive access to its root place: you cannot pass the same root place as `inout` alongside another borrow/inout in the same call, or access a binding directly while it is bound in `with { Cap: inout v }` or iterated in `for`.",
        bad_example: "swap(inout v[i], inout v[j])",
        good_example: "v.swap(i, j)",
    },
    ErrorExplanation {
        code: "E_INDEX_NON_COPY",
        category: "Ownership, Exclusivity, Views & Linearity",
        title: "Cannot move non-copyable element out of `v[i]`",
        rule: "Indexing `v[i]` cannot move an `owned` or `unique` element out by value. Use `v.at(i)` for a view (`Ref<T>`), `v[i].copy()` to clone (requires `Alloc`), or `v.take_at(i)` to remove.",
        bad_example: "let item: Vec<u8> = items[0]",
        good_example: "let item: Ref<Vec<u8>> = items.at(0)",
    },
    ErrorExplanation {
        code: "E_MISSING_INOUT",
        category: "Ownership, Exclusivity, Views & Linearity",
        title: "Missing `inout` keyword at call site",
        rule: "Passing an argument to an `inout` parameter requires writing `inout` explicitly at the call site: `f(inout x)` (except for the implicit `self` receiver in `x.method()`).",
        bad_example: "debit(acc, 50)",
        good_example: "debit(inout acc, 50)",
    },
    ErrorExplanation {
        code: "E_MOVE_FROM_BORROW",
        category: "Ownership, Exclusivity, Views & Linearity",
        title: "Cannot move out of borrowed parameter or place",
        rule: "A borrowed parameter (`x: T` or `inout x: T`) or borrowed field cannot be moved to a `take` parameter unless replaced or explicitly copied via `.copy()`.",
        bad_example: "pub fn dup(v: Vec<u8>) -> Vec<u8> uses [Alloc] { return take_vec(v) }",
        good_example: "pub fn dup(v: Vec<u8>) -> Vec<u8> uses [Alloc] { return take_vec(v.copy()) }",
    },
    ErrorExplanation {
        code: "E_MUT_REQUIRED",
        category: "Ownership, Exclusivity, Views & Linearity",
        title: "Mutation requires `let mut` or `inout` binding",
        rule: "Mutating a local variable, assigning to its fields, calling an `inout self` method, or passing `inout x` requires `x` to be declared `let mut x` or be an `inout` parameter.",
        bad_example: "let v: Vec<u32> = Vec.new()\nv.push(1)",
        good_example: "let mut v: Vec<u32> = Vec.new()\nv.push(1)",
    },
    ErrorExplanation {
        code: "E_SHARED_COPY_NO_ALLOC",
        category: "Ownership, Exclusivity, Views & Linearity",
        title: "Copying `shared` value requires `Alloc` capability",
        rule: "Implicitly copying or moving a `shared` value (`String`, `Shared<T>`, closures) increments its reference count and is only permitted when `Alloc` is available; without `Alloc`, only read-only borrows are allowed.",
        bad_example: "pub fn dup(s: String) -> String { return s }",
        good_example: "pub fn dup(s: String) -> String uses [Alloc] { return s }",
    },
    ErrorExplanation {
        code: "E_UNEXPECTED_INOUT",
        category: "Ownership, Exclusivity, Views & Linearity",
        title: "Unexpected `inout` at call site",
        rule: "`inout` at a call site is only allowed when the corresponding callee parameter is declared `inout`.",
        bad_example: "read_len(inout v)",
        good_example: "read_len(v)",
    },
    ErrorExplanation {
        code: "E_UNIQUE_NOT_CONSUMED",
        category: "Ownership, Exclusivity, Views & Linearity",
        title: "`unique` linear value not consumed on normal exit",
        rule: "Every `unique` value must be explicitly consumed along every normal control-flow path (returned, moved into a `take` consumer, or `.discard()`ed). On `fail`/`?`/cancel paths, the compiler calls `discard(take self)` automatically.",
        bad_example: "pub fn open_and_forget() uses [Hardware] {\n    unsafe { let m: Mmio<Regs> = Hardware.map(0x1000) }\n}",
        good_example: "pub fn open_and_close() uses [Hardware] {\n    unsafe {\n        let m: Mmio<Regs> = Hardware.map(0x1000)\n        close_mmio(m)\n    }\n}",
    },
    ErrorExplanation {
        code: "E_USE_AFTER_MOVE",
        category: "Ownership, Exclusivity, Views & Linearity",
        title: "Use of moved `owned` or `unique` value",
        rule: "`owned` and `unique` values are never implicitly copied; passing them to a `take` parameter or moving them invalidates the source binding. For `owned` values, call `.copy()` explicitly (requires `Alloc`) if you need another copy.",
        bad_example: "consume(v)\nlet n = v.len()",
        good_example: "let n = v.len()\nconsume(v)",
    },
    ErrorExplanation {
        code: "E_VIEW_ESCAPE_ASSIGN",
        category: "Ownership, Exclusivity, Views & Linearity",
        title: "Cannot store view into `inout` parameter from unrelated origin",
        rule: "Assigning a view into an `inout` parameter (or its field) is only allowed if the view derives from that same parameter or from `static` storage; otherwise it could outlive the local owner.",
        bad_example: "pub fn stash(inout slot: Token, local_buf: String) {\n    slot = Token(text: local_buf.as_str())\n}",
        good_example: "pub fn stash(inout slot: Token) {\n    slot = Token(text: \"static\")\n}",
    },
    ErrorExplanation {
        code: "E_VIEW_ESCAPES_LOCAL",
        category: "Ownership, Exclusivity, Views & Linearity",
        title: "View would outlive local storage",
        rule: "A returned view (`str`, `Slice<T>`, `Ref<T>`, `view struct`) may only derive from borrowed function parameters or `static` data — never from a local variable created inside the function.",
        bad_example: "pub fn bad() -> str uses [Alloc] {\n    let s = String.new()\n    return s.as_str()\n}",
        good_example: "pub fn good() -> String uses [Alloc] {\n    return String.new()\n}",
    },
    ErrorExplanation {
        code: "E_VIEW_SELF_REF",
        category: "Ownership, Exclusivity, Views & Linearity",
        title: "Cannot return reference to a `view` parameter's own storage",
        rule: "By Faro's Content-Origin Derivation Rule, returning a view derived from a `view` parameter's content (e.g., `self.src.slice(...)`) is valid, but returning a `Ref<T>`/`MutRef<T>` to the `view` parameter's own fields/storage (e.g., `Ref` to `self.pos`) is forbidden because the `view` struct itself is passed by value/temporary borrow.",
        bad_example: "impl Lexer {\n    pub fn bad_ref(self) -> Ref<usize> { return self.pos_ref() }\n}",
        good_example: "impl Lexer {\n    pub fn next_word(inout self) -> Option<str> { return Some(self.src.slice(0, 1)) }\n}",
    },
];

pub fn explain_code(code: &str) -> Option<&'static ErrorExplanation> {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return None;
    }
    EXPLANATIONS
        .iter()
        .find(|e| e.code.eq_ignore_ascii_case(trimmed))
}

fn tokenize(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|tok| !tok.is_empty())
        .map(|tok| tok.to_ascii_uppercase())
        .collect()
}

pub fn suggest_codes(query: &str) -> Vec<&'static str> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let upper = trimmed.to_ascii_uppercase();
    let query_tokens = tokenize(trimmed);

    let mut scored: Vec<(u32, &'static str)> = EXPLANATIONS
        .iter()
        .filter_map(|exp| {
            let mut score: u32 = 0;

            if exp.code == upper {
                score += 1000;
            } else if exp.code.starts_with(&upper) {
                score += 500;
            } else if exp.code.contains(&upper) {
                score += 300;
            } else if upper.starts_with("E_") && exp.code.starts_with(&upper[..upper.len().min(6)])
            {
                score += 40;
            }

            let code_tokens = tokenize(exp.code);
            let title_tokens = tokenize(exp.title);
            let cat_tokens = tokenize(exp.category);
            let rule_tokens = tokenize(exp.rule);

            for qt in &query_tokens {
                if qt == "E" {
                    continue;
                }
                if code_tokens.iter().any(|ct| ct == qt) {
                    score += 120;
                } else if code_tokens.iter().any(|ct| ct.starts_with(qt)) {
                    score += 80;
                } else if code_tokens.iter().any(|ct| ct.contains(qt)) {
                    score += 50;
                }

                if title_tokens.iter().any(|tt| tt == qt) {
                    score += 40;
                } else if title_tokens.iter().any(|tt| tt.contains(qt)) {
                    score += 20;
                }

                if cat_tokens.iter().any(|ct| ct == qt) {
                    score += 25;
                }
                if rule_tokens.iter().any(|rt| rt == qt) {
                    score += 10;
                }
            }

            if score == 0 {
                let title_upper = exp.title.to_ascii_uppercase();
                let rule_upper = exp.rule.to_ascii_uppercase();
                if title_upper.contains(&upper) {
                    score += 60;
                } else if rule_upper.contains(&upper) {
                    score += 30;
                }
            }

            (score > 0).then_some((score, exp.code))
        })
        .collect();

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    scored.truncate(5);
    scored.into_iter().map(|(_, code)| code).collect()
}

pub fn all_codes() -> Vec<&'static str> {
    EXPLANATIONS.iter().map(|e| e.code).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    const EXPECTED_CODES: &[&str] = &[
        // Lexer (5)
        "E_LEX_INVALID_CHAR",
        "E_LEX_INVALID_INT",
        "E_LEX_UNEXPECTED_CHAR",
        "E_LEX_UNTERMINATED_COMMENT",
        "E_LEX_UNTERMINATED_STRING",
        // Syntax (1)
        "E_SYNTAX",
        // Rustisms (10)
        "E_RUSTISM_AS_CAST",
        "E_RUSTISM_ASYNC_FN",
        "E_RUSTISM_BRACE_STRUCT",
        "E_RUSTISM_DEREF",
        "E_RUSTISM_DOUBLE_COLON",
        "E_RUSTISM_DYN_IMPL_TRAIT",
        "E_RUSTISM_LIFETIME",
        "E_RUSTISM_MACRO",
        "E_RUSTISM_REF_BORROW",
        "E_RUSTISM_TURBOFISH",
        // Symbols & Visibility (14)
        "E_DUPLICATE_DEF",
        "E_DUPLICATE_FIELD",
        "E_PRIVATE_FIELD",
        "E_PRIVATE_FN_USES",
        "E_PUB_FIELD_READONLY",
        "E_RESERVED_NAME_SHADOWED",
        "E_STRUCT_PRIVATE_FIELD",
        "E_UNKNOWN_ARG",
        "E_UNKNOWN_ATTR",
        "E_UNKNOWN_FIELD",
        "E_UNKNOWN_METHOD",
        "E_UNKNOWN_TYPE",
        "E_UNKNOWN_VARIANT",
        "E_UNRESOLVED_NAME",
        // Types, Value Forms & MMIO (16)
        "E_ARITY_MISMATCH",
        "E_IMMUTABLE_REF_WRITE",
        "E_MATCH_NON_EXHAUSTIVE",
        "E_MMIO_NON_VOLATILE",
        "E_MMIO_NOT_REPR_C",
        "E_NO_OP_OVERLOAD",
        "E_NO_STRUCTURAL_EQ",
        "E_NOT_CALLABLE",
        "E_NOT_INDEXABLE",
        "E_NOT_ITERABLE",
        "E_RECURSIVE_TYPE",
        "E_SHARED_NOT_IMMUTABLE",
        "E_STATIC_SHARED_FORBIDDEN",
        "E_TYPE_MISMATCH",
        "E_UNIQUE_IN_NON_UNIQUE",
        "E_VIEW_IN_NON_VIEW",
        // Errors & Contracts (10)
        "E_CONTRACT_IMPURE",
        "E_CONTRACT_NOT_BOOL",
        "E_DECREASES_NOT_INT",
        "E_ERROR_NOT_ENUM",
        "E_ERROR_NOT_SUBSET",
        "E_OLD_OUTSIDE_POSTCONDITION",
        "E_QUANTIFIER_OUTSIDE_CONTRACT",
        "E_TRY_ON_INFALLIBLE",
        "E_UNDECLARED_ERROR",
        "E_UNHANDLED_ERROR",
        // Capabilities, Unsafe & Async (7)
        "E_ASYNC_NOT_AWAITED",
        "E_AWAIT_NON_ASYNC",
        "E_CAP_MISSING",
        "E_ROOT_CAP_DISALLOWED",
        "E_STRUCTURAL_CAP_WITH",
        "E_UNSAFE_REQUIRED",
        "E_WITH_INOUT_REQUIRED",
        // Ownership, Exclusivity, Views & Linearity (15)
        "E_BORROWED_BY_VIEW",
        "E_DISCARD_INVALID",
        "E_ESCAPING_CLOSURE_BORROW",
        "E_EXCLUSIVITY_CONFLICT",
        "E_INDEX_NON_COPY",
        "E_MISSING_INOUT",
        "E_MOVE_FROM_BORROW",
        "E_MUT_REQUIRED",
        "E_SHARED_COPY_NO_ALLOC",
        "E_UNEXPECTED_INOUT",
        "E_UNIQUE_NOT_CONSUMED",
        "E_USE_AFTER_MOVE",
        "E_VIEW_ESCAPE_ASSIGN",
        "E_VIEW_ESCAPES_LOCAL",
        "E_VIEW_SELF_REF",
    ];

    #[test]
    fn covers_all_compiler_diagnostic_codes_with_valid_fields() {
        let codes = all_codes();
        let unique: BTreeSet<&str> = codes.iter().copied().collect();
        assert_eq!(
            unique.len(),
            codes.len(),
            "duplicate diagnostic codes found"
        );
        assert_eq!(
            codes.len(),
            EXPECTED_CODES.len(),
            "expected {} codes, got {}",
            EXPECTED_CODES.len(),
            codes.len()
        );

        for &code in EXPECTED_CODES {
            let exp =
                explain_code(code).unwrap_or_else(|| panic!("missing explanation for {code}"));
            assert_eq!(exp.code, code);
            assert!(!exp.category.trim().is_empty(), "{code} empty category");
            assert!(!exp.title.trim().is_empty(), "{code} empty title");
            assert!(!exp.rule.trim().is_empty(), "{code} empty rule");
            assert!(
                !exp.bad_example.trim().is_empty(),
                "{code} empty bad_example"
            );
            assert!(
                !exp.good_example.trim().is_empty(),
                "{code} empty good_example"
            );
            assert_ne!(
                exp.bad_example, exp.good_example,
                "{code} bad and good examples should differ"
            );
        }
    }

    #[test]
    fn explain_code_supports_case_insensitive_trimmed_lookup() {
        let exact = explain_code("E_CAP_MISSING").expect("E_CAP_MISSING");
        let lower = explain_code("  e_cap_missing  ").expect("lowercase trimmed");
        assert_eq!(exact, lower);
        assert_eq!(explain_code(""), None);
        assert_eq!(explain_code("   "), None);
        assert_eq!(explain_code("E_DOES_NOT_EXIST"), None);
    }

    #[test]
    fn suggest_codes_returns_relevant_up_to_five_for_unknown_queries() {
        assert_eq!(explain_code("E_CAP_MISS"), None);
        let cap_suggestions = suggest_codes("E_CAP_MISS");
        assert!(!cap_suggestions.is_empty());
        assert!(cap_suggestions.len() <= 5);
        assert!(cap_suggestions.contains(&"E_CAP_MISSING"));

        let rustism_suggestions = suggest_codes("RUSTISM");
        assert_eq!(rustism_suggestions.len(), 5);
        assert!(rustism_suggestions
            .iter()
            .all(|c| c.starts_with("E_RUSTISM_")));

        let view_suggestions = suggest_codes("view escape");
        assert!(!view_suggestions.is_empty());
        assert!(view_suggestions.len() <= 5);
        assert!(view_suggestions
            .iter()
            .any(|c| c == &"E_VIEW_ESCAPES_LOCAL" || c == &"E_VIEW_ESCAPE_ASSIGN"));

        let mmio_suggestions = suggest_codes("mmio");
        assert!(mmio_suggestions.contains(&"E_MMIO_NOT_REPR_C"));
        assert!(mmio_suggestions.contains(&"E_MMIO_NON_VOLATILE"));

        let cast_suggestions = suggest_codes("as cast");
        assert!(cast_suggestions.contains(&"E_RUSTISM_AS_CAST"));

        assert!(suggest_codes("   ").is_empty());
    }

    #[test]
    fn explanation_serializes_to_json_cleanly() {
        let exp = explain_code("E_RUSTISM_DOUBLE_COLON").expect("E_RUSTISM_DOUBLE_COLON");
        let j = exp.to_json();
        assert_eq!(
            j.get("code").and_then(Json::as_str),
            Some("E_RUSTISM_DOUBLE_COLON")
        );
        assert!(j.get("category").and_then(Json::as_str).is_some());
        assert!(j.get("title").and_then(Json::as_str).is_some());
        assert!(j.get("rule").and_then(Json::as_str).is_some());
        assert!(j.get("bad_example").and_then(Json::as_str).is_some());
        assert!(j.get("good_example").and_then(Json::as_str).is_some());
    }

    #[test]
    fn all_good_examples_parse_without_syntax_or_lex_diagnostics() {
        for &code in EXPECTED_CODES {
            let exp = explain_code(code).unwrap_or_else(|| panic!("missing {code}"));
            let stripped = exp
                .good_example
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty() && !l.starts_with("//"))
                .unwrap_or("");
            let wrapped = if stripped.starts_with("contract") {
                format!(
                    "pub fn _ex(x: i32, xs: Slice<i32>) -> i32\n{}\n{{ return x + 1 }}",
                    exp.good_example
                )
            } else if [
                "pub ",
                "fn ",
                "struct ",
                "unique struct ",
                "view struct ",
                "enum ",
                "cap ",
                "impl ",
                "static ",
                "const ",
                "type ",
                "mod ",
                "use ",
                "@",
                "/*",
            ]
            .iter()
            .any(|p| stripped.starts_with(p))
            {
                exp.good_example.to_string()
            } else {
                format!("fn _ex() {{\n{}\n}}", exp.good_example)
            };
            let parsed = faro_syntax::parse_file(code, &wrapped);
            assert!(
                parsed.diagnostics.is_empty(),
                "{code} good_example failed to parse cleanly:\nsource:\n{wrapped}\ndiagnostics: {:#?}",
                parsed.diagnostics
            );
        }
    }
}

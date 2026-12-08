# Faro SP1 Plan 3: Name Resolution, Built-in Prelude, Type System, Value Forms, Error Sets & Contract Typing Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build `crates/faro-types` implementing Faro v0.2's name resolution, built-in Phase 0a prelude loader, contextual type checker, 5-way value-form & `Sendable` classifier, Zig-style error sets (`T ! E1 | E2`, `fail`, `?` subset checking, `match` exhaustiveness), and contract typing/purity checks, and wire it into `faro check --json`.

**Architecture:** `crates/faro-types` sits cleanly between `faro-syntax` (Plan 2) and `faro-check` (Plan 4: ownership, view derivation, exclusivity, `unique` linearity, capability inference). It operates as pure immutable passes over `ast::File`s and returns a `TypeCheckOutput` containing the resolved `SymbolTable`, per-type `TypeProperties`, span-keyed `expr_types`, and `Vec<Diagnostic>` so Plan 4 can inspect resolved types in O(1) without duplicating the AST. Zero third-party crates (Rust stdlib only).

**Tech Stack:** Rust (`rustc 1.100+`, edition `2021`, zero third-party crates), depending only on `faro-diag` and `faro-syntax`, embedding `spec/std/phase0a_prelude.faro` via `include_str!`.

## Global Constraints

- Zero third-party crates in `Cargo.toml` (stdlib only); zero compiler/clippy warnings (`RUSTFLAGS="-D warnings"`).
- Predeclared names cannot be shadowed (`E_RESERVED_NAME_SHADOWED`): `old`, `forall`, `exists`, `result`, `err`, `Self`, `size_of`, `align_of`, `Some`, `None`, `Ok`, `Err`, `assert` (§3.3).
- Closed attribute set (`E_UNKNOWN_ATTR`): `@packed`, `@align`, `@repr`, `@section`, `@export`, `@interrupt`, `@panic_handler`, `@verify`, `@test` (§3.4).
- Visibility rules: `pub` items declare full signatures and `uses`; private functions MUST omit `uses` (`E_PRIVATE_FN_USES`, §3.1/§5.6); `pub` struct fields are read-only outside their defining module (`E_PUB_FIELD_READONLY`, §6.3); cross-module struct construction requires all fields `pub` (`E_STRUCT_PRIVATE_FIELD`, §6.3).
- No implicit numeric conversions (`u32` ≠ `u64`); integer/float/string literals type-check contextually; `static str` is a subtype of `str`; string literal adopts `static str`, `str`, or `String`; array literal `[...]` adopts `[T; N]`, `Slice<T>`, or `Vec<T>` (§3.1, §4.8).
- No operator overloading: `+ - * / %` numeric only (`E_NO_OP_OVERLOAD` on string `+`); `& | ^ << >>` integer only; `< <= > >=` numeric only; `== !=` requires `structural_eq` (no float, `unique`, `MutRef`/`MutSlice`, or closures -> `E_NO_STRUCTURAL_EQ`, §3.1/§4.1).
- Value-form invariants: non-`view` struct cannot contain `view` field (`E_VIEW_IN_NON_VIEW`, §4.4); non-`unique` struct cannot contain `unique` field (`E_UNIQUE_IN_NON_UNIQUE`, §4.1); `Shared<T>` requires deeply immutable `T` (`E_SHARED_NOT_IMMUTABLE`, §4.6).
- Error sets (§6.1): errors must be `enum`s (`E_ERROR_NOT_ENUM`); `fail e` checks membership (`E_UNDECLARED_ERROR`); `?` requires callee error set ⊆ caller error set (`E_ERROR_NOT_SUBSET`); `match` checks exhaustiveness (`E_MATCH_NON_EXHAUSTIVE`).
- Contracts (§6.3): `require`/`ensure`/`onfail`/`invariant` must be `bool` (`E_CONTRACT_NOT_BOOL`), `decreases` must be integer (`E_DECREASES_NOT_INT`), `result` only in `ensure`, `err` only in `onfail`, `old(e)` only in `ensure`/`onfail`, contract expressions must be pure (`E_CONTRACT_IMPURE`).
- All 5 self-contained spec programs (`01_ledger_contract.faro`, `02_view_lexer.faro`, `06_kernel_uart.faro`, `08_ui_counter_view.faro`, `09_verify_find.faro`) must pass full `faro check --json` with **0 diagnostics** and single-file latency **< 50ms**.

---

## File Structure

```text
Cargo.toml                                     # Modify: add crates/faro-types to workspace members
crates/
  faro-types/
    Cargo.toml                                 # Create: depends on faro-diag, faro-syntax
    src/
      lib.rs                                   # Create: CheckUnit, TypeCheckOutput, check_files()
      ty.rs                                    # Create: PrimTy, Ty, RetTy, ValueForm, TypeProperties, subst()
      symbols.rs                               # Create: SymbolTable, prelude loader, closed attrs, reserved-name checks
      value_form.rs                            # Create: ValueForm/Sendable/deeply_immutable/structural_eq classifier
      checker.rs                               # Create: contextual type checker, Ref/MutRef/Mmio projection, error sets, match exhaustiveness, contract typing & purity
    tests/
      type_corpus_tests.rs                     # Create: integration tests on self-contained spec examples, Store+Handle graphs, negative type/value-form/error/contract tests
  faro-cli/
    Cargo.toml                                 # Modify: depend on faro-types
    src/
      main.rs                                  # Modify: default `faro check` runs syntax + faro-types; add `--syntax-only`
    tests/
      cli_tests.rs                             # Modify: test full `faro check --json` on valid & type-error files + `--syntax-only` on all 10 syntax examples
```

---

### Task 1: `crates/faro-types` Crate Setup & Core Type Representation (`ty.rs`)

**Files:**
- Modify: `Cargo.toml`
- Create: `crates/faro-types/Cargo.toml`
- Create: `crates/faro-types/src/lib.rs`
- Create: `crates/faro-types/src/ty.rs`

**Interfaces:**
- Consumes: `faro_syntax::ast::ParamMode`
- Produces: Crate `faro_types::ty` exporting:
  - `PrimTy` (`U8`, `U16`, `U32`, `U64`, `Usize`, `I8`, `I16`, `I32`, `I64`, `Isize`, `F32`, `F64`, `Bool`, `Char`, `Never`, `StaticStr`, `Str`, `String`, `Unit`) with `from_name(&str) -> Option<PrimTy>`, `name(self) -> &'static str`, `is_int(self)`, `is_float(self)`, `is_numeric(self)`
  - `RetTy { pub ty: Ty, pub errors: BTreeSet<String> }`
  - `Ty` (`Prim(PrimTy)`, `Named { name: String, args: Vec<Ty> }`, `Tuple(Vec<Ty>)`, `Array(Box<Ty>, usize)`, `Fn { params: Vec<(ParamMode, Ty)>, ret: Box<RetTy>, uses: Vec<String> }`, `TypeParam(String)`, `Range(Box<Ty>)`, `IntVar`, `FloatVar`, `StrLit`, `Error`) with `display(&self) -> String`, `subst(&self, map: &HashMap<String, Ty>) -> Ty`, `is_error(&self)`, `is_int_like(&self)`, `is_numeric_like(&self)`
  - `ValueForm` (`Trivial`, `Shared`, `Owned`, `Unique`, `View`)
  - `TypeProperties { pub form: ValueForm, pub sendable: bool, pub deeply_immutable: bool, pub structural_eq: bool }`

- [ ] **Step 1: Add `crates/faro-types` to `Cargo.toml` and create `crates/faro-types/Cargo.toml`**

Update root `Cargo.toml`:

```toml
[workspace]
resolver = "2"
members = [
    "crates/faro-diag",
    "crates/faro-syntax",
    "crates/faro-types",
    "crates/faro-cli",
]
```

Create `crates/faro-types/Cargo.toml`:

```toml
[package]
name = "faro-types"
version = "0.1.0"
edition = "2021"

[dependencies]
faro-diag = { path = "../faro-diag" }
faro-syntax = { path = "../faro-syntax" }
```

- [ ] **Step 2: Write failing unit tests in `crates/faro-types/src/ty.rs` (minimal stub + tests)**

Create `crates/faro-types/src/lib.rs`:

```rust
pub mod ty;
```

Create `crates/faro-types/src/ty.rs`:

```rust
use faro_syntax::ast::ParamMode;
use std::collections::{BTreeSet, HashMap};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PrimTy {
    U8,
    U16,
    U32,
    U64,
    Usize,
    I8,
    I16,
    I32,
    I64,
    Isize,
    F32,
    F64,
    Bool,
    Char,
    Never,
    StaticStr,
    Str,
    String,
    Unit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetTy {
    pub ty: Ty,
    pub errors: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ty {
    Prim(PrimTy),
    Named {
        name: String,
        args: Vec<Ty>,
    },
    Tuple(Vec<Ty>),
    Array(Box<Ty>, usize),
    Fn {
        params: Vec<(ParamMode, Ty)>,
        ret: Box<RetTy>,
        uses: Vec<String>,
    },
    TypeParam(String),
    Range(Box<Ty>),
    IntVar,
    FloatVar,
    StrLit,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueForm {
    Trivial,
    Shared,
    Owned,
    Unique,
    View,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypeProperties {
    pub form: ValueForm,
    pub sendable: bool,
    pub deeply_immutable: bool,
    pub structural_eq: bool,
}

impl PrimTy {
    pub fn from_name(_s: &str) -> Option<Self> {
        todo!()
    }
}

impl Ty {
    pub fn display(&self) -> String {
        todo!()
    }

    pub fn subst(&self, _map: &HashMap<String, Ty>) -> Ty {
        todo!()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_primitive_names() {
        assert_eq!(PrimTy::from_name("u64"), Some(PrimTy::U64));
        assert_eq!(PrimTy::from_name("Never"), Some(PrimTy::Never));
        assert_eq!(PrimTy::from_name("str"), Some(PrimTy::Str));
        assert_eq!(PrimTy::from_name("String"), Some(PrimTy::String));
        assert_eq!(PrimTy::from_name("Account"), None);
    }

    #[test]
    fn substitutes_type_parameters_recursively() {
        let mut map = HashMap::new();
        map.insert("T".into(), Ty::Prim(PrimTy::U32));
        let generic = Ty::Named {
            name: "Option".into(),
            args: vec![Ty::Named {
                name: "Ref".into(),
                args: vec![Ty::TypeParam("T".into())],
            }],
        };
        let inst = generic.subst(&map);
        assert_eq!(inst.display(), "Option<Ref<u32>>");
    }
}
```

- [ ] **Step 3: Run test to verify RED**

Run: `cargo test -p faro-types`
Expected: FAIL with `not yet implemented`.

- [ ] **Step 4: Implement full `crates/faro-types/src/ty.rs`**

Replace `crates/faro-types/src/ty.rs` with:

```rust
use faro_syntax::ast::ParamMode;
use std::collections::{BTreeSet, HashMap};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PrimTy {
    U8,
    U16,
    U32,
    U64,
    Usize,
    I8,
    I16,
    I32,
    I64,
    Isize,
    F32,
    F64,
    Bool,
    Char,
    Never,
    StaticStr,
    Str,
    String,
    Unit,
}

impl PrimTy {
    pub fn from_name(s: &str) -> Option<Self> {
        Some(match s {
            "u8" => Self::U8,
            "u16" => Self::U16,
            "u32" => Self::U32,
            "u64" => Self::U64,
            "usize" => Self::Usize,
            "i8" => Self::I8,
            "i16" => Self::I16,
            "i32" => Self::I32,
            "i64" => Self::I64,
            "isize" => Self::Isize,
            "f32" => Self::F32,
            "f64" => Self::F64,
            "bool" => Self::Bool,
            "char" => Self::Char,
            "Never" => Self::Never,
            "str" => Self::Str,
            "String" => Self::String,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::U8 => "u8",
            Self::U16 => "u16",
            Self::U32 => "u32",
            Self::U64 => "u64",
            Self::Usize => "usize",
            Self::I8 => "i8",
            Self::I16 => "i16",
            Self::I32 => "i32",
            Self::I64 => "i64",
            Self::Isize => "isize",
            Self::F32 => "f32",
            Self::F64 => "f64",
            Self::Bool => "bool",
            Self::Char => "char",
            Self::Never => "Never",
            Self::StaticStr => "static str",
            Self::Str => "str",
            Self::String => "String",
            Self::Unit => "()",
        }
    }

    pub fn is_int(self) -> bool {
        matches!(
            self,
            Self::U8
                | Self::U16
                | Self::U32
                | Self::U64
                | Self::Usize
                | Self::I8
                | Self::I16
                | Self::I32
                | Self::I64
                | Self::Isize
        )
    }

    pub fn is_float(self) -> bool {
        matches!(self, Self::F32 | Self::F64)
    }

    pub fn is_numeric(self) -> bool {
        self.is_int() || self.is_float()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetTy {
    pub ty: Ty,
    pub errors: BTreeSet<String>,
}

impl RetTy {
    pub fn pure(ty: Ty) -> Self {
        Self {
            ty,
            errors: BTreeSet::new(),
        }
    }

    pub fn unit() -> Self {
        Self::pure(Ty::Prim(PrimTy::Unit))
    }

    pub fn subst(&self, map: &HashMap<String, Ty>) -> Self {
        Self {
            ty: self.ty.subst(map),
            errors: self.errors.clone(),
        }
    }

    pub fn display(&self) -> String {
        if self.errors.is_empty() {
            self.ty.display()
        } else {
            let errs: Vec<&str> = self.errors.iter().map(String::as_str).collect();
            format!("{} ! {}", self.ty.display(), errs.join(" | "))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ty {
    Prim(PrimTy),
    Named {
        name: String,
        args: Vec<Ty>,
    },
    Tuple(Vec<Ty>),
    Array(Box<Ty>, usize),
    Fn {
        params: Vec<(ParamMode, Ty)>,
        ret: Box<RetTy>,
        uses: Vec<String>,
    },
    TypeParam(String),
    Range(Box<Ty>),
    /// Untyped integer literal (e.g. `0`, `0x20`) awaiting contextual numeric type
    IntVar,
    /// Untyped float literal awaiting `f32`/`f64`
    FloatVar,
    /// String literal awaiting `static str`, `str`, or `String`
    StrLit,
    Error,
}

impl Ty {
    pub fn is_error(&self) -> bool {
        matches!(self, Ty::Error)
    }

    pub fn is_int_like(&self) -> bool {
        matches!(self, Ty::IntVar) || matches!(self, Ty::Prim(p) if p.is_int())
    }

    pub fn is_float_like(&self) -> bool {
        matches!(self, Ty::FloatVar) || matches!(self, Ty::Prim(p) if p.is_float())
    }

    pub fn is_numeric_like(&self) -> bool {
        self.is_int_like() || self.is_float_like()
    }

    pub fn is_never(&self) -> bool {
        matches!(self, Ty::Prim(PrimTy::Never))
    }

    pub fn display(&self) -> String {
        match self {
            Ty::Prim(p) => p.name().to_string(),
            Ty::Named { name, args } => {
                if args.is_empty() {
                    name.clone()
                } else {
                    let rendered: Vec<String> = args.iter().map(Ty::display).collect();
                    format!("{name}<{}>", rendered.join(", "))
                }
            }
            Ty::Tuple(elems) => {
                let rendered: Vec<String> = elems.iter().map(Ty::display).collect();
                format!("({})", rendered.join(", "))
            }
            Ty::Array(elem, len) => format!("[{}; {len}]", elem.display()),
            Ty::Fn { params, ret, uses } => {
                let ps: Vec<String> = params
                    .iter()
                    .map(|(m, t)| match m {
                        ParamMode::Borrow => t.display(),
                        ParamMode::Inout => format!("inout {}", t.display()),
                        ParamMode::Take => format!("take {}", t.display()),
                    })
                    .collect();
                let uses_part = if uses.is_empty() {
                    String::new()
                } else {
                    format!(" uses [{}]", uses.join(", "))
                };
                format!("fn({}) -> {}{}", ps.join(", "), ret.display(), uses_part)
            }
            Ty::TypeParam(name) => name.clone(),
            Ty::Range(inner) => format!("Range<{}>", inner.display()),
            Ty::IntVar => "{integer}".to_string(),
            Ty::FloatVar => "{float}".to_string(),
            Ty::StrLit => "static str".to_string(),
            Ty::Error => "<error>".to_string(),
        }
    }

    pub fn subst(&self, map: &HashMap<String, Ty>) -> Ty {
        match self {
            Ty::TypeParam(name) => map.get(name).cloned().unwrap_or_else(|| self.clone()),
            Ty::Named { name, args } => Ty::Named {
                name: name.clone(),
                args: args.iter().map(|a| a.subst(map)).collect(),
            },
            Ty::Tuple(elems) => Ty::Tuple(elems.iter().map(|e| e.subst(map)).collect()),
            Ty::Array(elem, len) => Ty::Array(Box::new(elem.subst(map)), *len),
            Ty::Fn { params, ret, uses } => Ty::Fn {
                params: params.iter().map(|(m, t)| (*m, t.subst(map))).collect(),
                ret: Box::new(ret.subst(map)),
                uses: uses.clone(),
            },
            Ty::Range(inner) => Ty::Range(Box::new(inner.subst(map))),
            other => other.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueForm {
    Trivial,
    Shared,
    Owned,
    Unique,
    View,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypeProperties {
    pub form: ValueForm,
    pub sendable: bool,
    pub deeply_immutable: bool,
    pub structural_eq: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_primitive_names() {
        for name in [
            "u8", "u16", "u32", "u64", "usize", "i8", "i16", "i32", "i64", "isize", "f32", "f64",
            "bool", "char", "Never", "str", "String",
        ] {
            assert!(PrimTy::from_name(name).is_some(), "missing prim {name}");
        }
        assert!(PrimTy::U64.is_int());
        assert!(PrimTy::F64.is_float());
        assert!(!PrimTy::Bool.is_numeric());
        assert_eq!(PrimTy::from_name("Account"), None);
    }

    #[test]
    fn substitutes_type_parameters_recursively() {
        let mut map = HashMap::new();
        map.insert("T".into(), Ty::Prim(PrimTy::U32));
        let generic = Ty::Named {
            name: "Option".into(),
            args: vec![Ty::Named {
                name: "Ref".into(),
                args: vec![Ty::TypeParam("T".into())],
            }],
        };
        let inst = generic.subst(&map);
        assert_eq!(inst.display(), "Option<Ref<u32>>");
    }

    #[test]
    fn formats_fallible_fn_type() {
        let mut errs = BTreeSet::new();
        errs.insert("DbErr".into());
        errs.insert("ApiErr".into());
        let f = Ty::Fn {
            params: vec![(ParamMode::Inout, Ty::Prim(PrimTy::U64))],
            ret: Box::new(RetTy {
                ty: Ty::Prim(PrimTy::Bool),
                errors: errs,
            }),
            uses: vec!["Clock".into()],
        };
        assert_eq!(f.display(), "fn(inout u64) -> bool ! ApiErr | DbErr uses [Clock]");
    }
}
```

- [ ] **Step 5: Run tests to verify GREEN**

Run: `RUSTFLAGS="-D warnings" cargo test -p faro-types`
Expected: `test result: ok. 3 passed; 0 failed`.

- [ ] **Step 6: Commit**

```bash
git add Cargo.toml crates/faro-types
git commit -m "feat(types): add faro-types crate and core type representation"
```

---

### Task 2: Symbol Table, Built-in Prelude Loader, Closed Attributes & Reserved-Name Checks (`symbols.rs`)

**Files:**
- Create: `crates/faro-types/src/symbols.rs`
- Modify: `crates/faro-types/src/lib.rs` (export `pub mod symbols;`)

**Interfaces:**
- Consumes: `faro_syntax::{ast::*, parse_file}`, `faro_types::ty::*`, `faro_diag::{Diagnostic, Span}`, `spec/std/phase0a_prelude.faro` (via `include_str!`)
- Produces: `faro_types::symbols`:
  - `StructInfo`, `FieldInfo`, `EnumInfo`, `VariantInfo`, `FnInfo`, `ParamInfo`, `CapInfo`, `CapOpInfo`, `TraitInfo`, `StaticInfo`, `ConstInfo`, `TypeAliasInfo`
  - `SymbolTable` with:
    - `SymbolTable::with_prelude() -> Self`
    - `collect_file(&mut self, module_id: &str, file: &ast::File, diags: &mut Vec<Diagnostic>)`
    - `resolve_type_expr(&self, ty: &TypeExpr, type_params: &[String], diags: &mut Vec<Diagnostic>) -> Ty`
    - `resolve_ret_type(&self, ret: &Option<RetType>, type_params: &[String], diags: &mut Vec<Diagnostic>) -> RetTy`
    - `lookup_method(&self, receiver_type_name: &str, method: &str) -> Option<&FnInfo>`
    - `lookup_cap_op(&self, cap_name: &str, op: &str) -> Option<&FnInfo>`
    - `expand_cap_alias(&self, cap_name: &str) -> Vec<String>`
    - `check_reserved_shadow(name: &str, span: &Span, in_contract: bool, diags: &mut Vec<Diagnostic>)`
    - `validate_attrs(attrs: &[Attr], diags: &mut Vec<Diagnostic>)`

- [ ] **Step 1: Add `pub mod symbols;` to `crates/faro-types/src/lib.rs` and write `crates/faro-types/src/symbols.rs` with failing tests first**

Update `crates/faro-types/src/lib.rs`:

```rust
pub mod symbols;
pub mod ty;
```

Create `crates/faro-types/src/symbols.rs` with stub + tests to verify RED:

```rust
use crate::ty::{PrimTy, RetTy, Ty};
use faro_diag::{Diagnostic, Span};
use faro_syntax::ast::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub const CLOSED_ATTRS: &[&str] = &[
    "packed",
    "align",
    "repr",
    "section",
    "export",
    "interrupt",
    "panic_handler",
    "verify",
    "test",
];

pub const GLOBAL_RESERVED_NAMES: &[&str] = &["Some", "None", "Ok", "Err", "assert"];
pub const CONTRACT_RESERVED_NAMES: &[&str] = &["old", "forall", "exists", "result", "err"];

#[derive(Debug, Clone)]
pub struct SymbolTable {
    pub structs: HashMap<String, StructInfo>,
    pub enums: HashMap<String, EnumInfo>,
    pub fns: HashMap<String, FnInfo>,
    pub methods: HashMap<(String, String), FnInfo>,
    pub caps: HashMap<String, CapInfo>,
    pub traits: HashMap<String, TraitInfo>,
    pub type_aliases: HashMap<String, TypeAliasInfo>,
    pub consts: HashMap<String, ConstInfo>,
    pub statics: HashMap<String, StaticInfo>,
    pub mod_fns: HashMap<(String, String), FnInfo>,
}

#[derive(Debug, Clone)]
pub struct StructInfo {
    pub name: String,
    pub module_id: String,
    pub is_pub: bool,
    pub modifier: StructMod,
    pub is_repr_c: bool,
    pub type_params: Vec<String>,
    pub fields: Vec<FieldInfo>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct FieldInfo {
    pub is_pub: bool,
    pub name: String,
    pub ty: Ty,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct EnumInfo {
    pub name: String,
    pub module_id: String,
    pub is_pub: bool,
    pub type_params: Vec<String>,
    pub variants: BTreeMap<String, Vec<Ty>>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ParamInfo {
    pub mode: ParamMode,
    pub name: Option<String>,
    pub ty: Ty,
    pub is_self: bool,
}

#[derive(Debug, Clone)]
pub struct FnInfo {
    pub name: String,
    pub module_id: String,
    pub is_pub: bool,
    pub is_test: bool,
    pub is_extern: bool,
    pub type_params: Vec<String>,
    pub cap_params: Vec<String>,
    pub params: Vec<ParamInfo>,
    pub ret: RetTy,
    pub uses: Vec<String>,
    pub has_uses_clause: bool,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct CapInfo {
    pub name: String,
    pub ops: HashMap<String, FnInfo>,
    pub alias_targets: Option<Vec<String>>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct TraitInfo {
    pub name: String,
    pub type_params: Vec<String>,
    pub methods: HashMap<String, FnInfo>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct TypeAliasInfo {
    pub name: String,
    pub type_params: Vec<String>,
    pub ty: Ty,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ConstInfo {
    pub name: String,
    pub ty: Ty,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct StaticInfo {
    pub name: String,
    pub is_mut: bool,
    pub ty: Ty,
    pub span: Span,
}

impl SymbolTable {
    pub fn with_prelude() -> Self {
        todo!()
    }

    pub fn collect_file(&mut self, _module_id: &str, _file: &File, _diags: &mut Vec<Diagnostic>) {
        todo!()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use faro_syntax::parse_file;

    #[test]
    fn prelude_loads_builtins_and_ui_module() {
        let table = SymbolTable::with_prelude();
        assert!(table.structs.contains_key("Vec"));
        assert!(table.structs.contains_key("Store"));
        assert!(table.structs.contains_key("Mmio"));
        assert!(table.enums.contains_key("Option"));
        assert!(table.caps.contains_key("Clock"));
        assert!(table.caps.contains_key("Hardware"));
        assert!(table.caps.contains_key("Ui"));
        assert!(table.mod_fns.contains_key(&("ui".into(), "vstack".into())));
        assert!(table.methods.contains_key(&("Vec".into(), "with_capacity".into())));
    }

    #[test]
    fn rejects_unknown_attribute_and_private_fn_uses() {
        let src = "@custom_attr\npub fn a() {}\nfn priv_bad() uses [Alloc] {}\n";
        let parsed = parse_file("t.faro", src);
        assert!(parsed.diagnostics.is_empty());
        let mut table = SymbolTable::with_prelude();
        let mut diags = Vec::new();
        table.collect_file("t.faro", &parsed.file, &mut diags);
        let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_UNKNOWN_ATTR"), "{codes:?}");
        assert!(codes.contains(&"E_PRIVATE_FN_USES"), "{codes:?}");
    }
}
```

- [ ] **Step 2: Run test to verify RED**

Run: `cargo test -p faro-types`
Expected: FAIL with `not yet implemented`.

- [ ] **Step 3: Implement full `crates/faro-types/src/symbols.rs`**

Replace `crates/faro-types/src/symbols.rs` with:

```rust
use crate::ty::{PrimTy, RetTy, Ty};
use faro_diag::{Diagnostic, Span};
use faro_syntax::ast::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};

const PHASE0A_PRELUDE: &str = include_str!("../../../spec/std/phase0a_prelude.faro");

pub const CLOSED_ATTRS: &[&str] = &[
    "packed",
    "align",
    "repr",
    "section",
    "export",
    "interrupt",
    "panic_handler",
    "verify",
    "test",
];

pub const GLOBAL_RESERVED_NAMES: &[&str] = &["Some", "None", "Ok", "Err", "assert"];
pub const CONTRACT_RESERVED_NAMES: &[&str] = &["old", "forall", "exists", "result", "err"];

#[derive(Debug, Clone)]
pub struct SymbolTable {
    pub structs: HashMap<String, StructInfo>,
    pub enums: HashMap<String, EnumInfo>,
    pub fns: HashMap<String, FnInfo>,
    pub methods: HashMap<(String, String), FnInfo>,
    pub caps: HashMap<String, CapInfo>,
    pub traits: HashMap<String, TraitInfo>,
    pub type_aliases: HashMap<String, TypeAliasInfo>,
    pub consts: HashMap<String, ConstInfo>,
    pub statics: HashMap<String, StaticInfo>,
    pub mod_fns: HashMap<(String, String), FnInfo>,
}

#[derive(Debug, Clone)]
pub struct StructInfo {
    pub name: String,
    pub module_id: String,
    pub is_pub: bool,
    pub modifier: StructMod,
    pub is_repr_c: bool,
    pub type_params: Vec<String>,
    pub fields: Vec<FieldInfo>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct FieldInfo {
    pub is_pub: bool,
    pub name: String,
    pub ty: Ty,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct EnumInfo {
    pub name: String,
    pub module_id: String,
    pub is_pub: bool,
    pub type_params: Vec<String>,
    pub variants: BTreeMap<String, Vec<Ty>>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ParamInfo {
    pub mode: ParamMode,
    pub name: Option<String>,
    pub ty: Ty,
    pub is_self: bool,
}

#[derive(Debug, Clone)]
pub struct FnInfo {
    pub name: String,
    pub module_id: String,
    pub is_pub: bool,
    pub is_test: bool,
    pub is_extern: bool,
    pub type_params: Vec<String>,
    pub cap_params: Vec<String>,
    pub params: Vec<ParamInfo>,
    pub ret: RetTy,
    pub uses: Vec<String>,
    pub has_uses_clause: bool,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct CapInfo {
    pub name: String,
    pub ops: HashMap<String, FnInfo>,
    pub alias_targets: Option<Vec<String>>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct TraitInfo {
    pub name: String,
    pub type_params: Vec<String>,
    pub methods: HashMap<String, FnInfo>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct TypeAliasInfo {
    pub name: String,
    pub type_params: Vec<String>,
    pub ty: Ty,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ConstInfo {
    pub name: String,
    pub ty: Ty,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct StaticInfo {
    pub name: String,
    pub is_mut: bool,
    pub ty: Ty,
    pub span: Span,
}

pub fn validate_attrs(attrs: &[Attr], diags: &mut Vec<Diagnostic>) {
    for attr in attrs {
        if !CLOSED_ATTRS.contains(&attr.name.as_str()) {
            diags.push(Diagnostic::error(
                "E_UNKNOWN_ATTR",
                attr.span.clone(),
                format!(
                    "Unknown attribute `@{}`; allowed attributes are: {}.",
                    attr.name,
                    CLOSED_ATTRS.join(", ")
                ),
            ));
        }
    }
}

pub fn check_reserved_shadow(
    name: &str,
    span: &Span,
    in_contract: bool,
    diags: &mut Vec<Diagnostic>,
) {
    let is_reserved = GLOBAL_RESERVED_NAMES.contains(&name)
        || (in_contract && CONTRACT_RESERVED_NAMES.contains(&name))
        || name == "Self";
    if is_reserved {
        diags.push(Diagnostic::error(
            "E_RESERVED_NAME_SHADOWED",
            span.clone(),
            format!("Predeclared name `{name}` cannot be shadowed."),
        ));
    }
}

fn has_repr_c(attrs: &[Attr]) -> bool {
    attrs.iter().any(|a| {
        a.name == "repr"
            && a.args
                .iter()
                .any(|arg| matches!(arg, AttrArg::Ident(s) if s == "C"))
    })
}

fn eval_const_usize(expr: &Expr) -> Option<usize> {
    match &expr.kind {
        ExprKind::Int(raw) => {
            let clean = raw.replace('_', "");
            if let Some(hex) = clean.strip_prefix("0x").or_else(|| clean.strip_prefix("0X")) {
                usize::from_str_radix(hex, 16).ok()
            } else if let Some(bin) = clean.strip_prefix("0b").or_else(|| clean.strip_prefix("0B")) {
                usize::from_str_radix(bin, 2).ok()
            } else if let Some(oct) = clean.strip_prefix("0o").or_else(|| clean.strip_prefix("0O")) {
                usize::from_str_radix(oct, 8).ok()
            } else {
                clean.parse::<usize>().ok()
            }
        }
        _ => None,
    }
}

impl SymbolTable {
    pub fn empty() -> Self {
        Self {
            structs: HashMap::new(),
            enums: HashMap::new(),
            fns: HashMap::new(),
            methods: HashMap::new(),
            caps: HashMap::new(),
            traits: HashMap::new(),
            type_aliases: HashMap::new(),
            consts: HashMap::new(),
            statics: HashMap::new(),
            mod_fns: HashMap::new(),
        }
    }

    pub fn with_prelude() -> Self {
        let mut table = Self::empty();
        let parsed = faro_syntax::parse_file("<prelude>", PHASE0A_PRELUDE);
        assert!(
            parsed.diagnostics.is_empty(),
            "built-in prelude failed to parse: {:?}",
            parsed.diagnostics
        );
        let mut prelude_diags = Vec::new();
        table.collect_file("<prelude>", &parsed.file, &mut prelude_diags);
        table.register_builtin_primitives();
        table
    }

    fn register_builtin_primitives(&mut self) {
        let sp = Span::new("<prelude>", 0, 0);
        let all_ints = [
            PrimTy::U8,
            PrimTy::U16,
            PrimTy::U32,
            PrimTy::U64,
            PrimTy::Usize,
            PrimTy::I8,
            PrimTy::I16,
            PrimTy::I32,
            PrimTy::I64,
            PrimTy::Isize,
        ];
        let to_string_targets = [
            PrimTy::U8,
            PrimTy::U16,
            PrimTy::U32,
            PrimTy::U64,
            PrimTy::Usize,
            PrimTy::I8,
            PrimTy::I16,
            PrimTy::I32,
            PrimTy::I64,
            PrimTy::Isize,
            PrimTy::F32,
            PrimTy::F64,
            PrimTy::Bool,
            PrimTy::Char,
        ];

        for prim in to_string_targets {
            self.methods.insert(
                (prim.name().to_string(), "to_string".to_string()),
                FnInfo {
                    name: "to_string".into(),
                    module_id: "<prelude>".into(),
                    is_pub: true,
                    is_test: false,
                    is_extern: false,
                    type_params: vec![],
                    cap_params: vec![],
                    params: vec![ParamInfo {
                        mode: ParamMode::Borrow,
                        name: Some("self".into()),
                        ty: Ty::Prim(prim),
                        is_self: true,
                    }],
                    ret: RetTy::pure(Ty::Prim(PrimTy::String)),
                    uses: vec!["Alloc".into()],
                    has_uses_clause: true,
                    span: sp.clone(),
                },
            );
        }

        // Explicit numeric conversions: `u64.from_u32(x)`, etc. + wrapping/checked/saturating ops
        for target in all_ints {
            for src in all_ints {
                let mname = format!("from_{}", src.name());
                self.methods.insert(
                    (target.name().to_string(), mname.clone()),
                    FnInfo {
                        name: mname,
                        module_id: "<prelude>".into(),
                        is_pub: true,
                        is_test: false,
                        is_extern: false,
                        type_params: vec![],
                        cap_params: vec![],
                        params: vec![ParamInfo {
                            mode: ParamMode::Borrow,
                            name: Some("value".into()),
                            ty: Ty::Prim(src),
                            is_self: false,
                        }],
                        ret: RetTy::pure(Ty::Prim(target)),
                        uses: vec![],
                        has_uses_clause: false,
                        span: sp.clone(),
                    },
                );
            }
            for op in [
                "wrapping_add",
                "wrapping_sub",
                "wrapping_mul",
                "saturating_add",
                "saturating_sub",
                "saturating_mul",
            ] {
                self.methods.insert(
                    (target.name().to_string(), op.to_string()),
                    FnInfo {
                        name: op.into(),
                        module_id: "<prelude>".into(),
                        is_pub: true,
                        is_test: false,
                        is_extern: false,
                        type_params: vec![],
                        cap_params: vec![],
                        params: vec![
                            ParamInfo {
                                mode: ParamMode::Borrow,
                                name: Some("self".into()),
                                ty: Ty::Prim(target),
                                is_self: true,
                            },
                            ParamInfo {
                                mode: ParamMode::Borrow,
                                name: Some("rhs".into()),
                                ty: Ty::Prim(target),
                                is_self: false,
                            },
                        ],
                        ret: RetTy::pure(Ty::Prim(target)),
                        uses: vec![],
                        has_uses_clause: false,
                        span: sp.clone(),
                    },
                );
            }
            for op in ["checked_add", "checked_sub", "checked_mul"] {
                self.methods.insert(
                    (target.name().to_string(), op.to_string()),
                    FnInfo {
                        name: op.into(),
                        module_id: "<prelude>".into(),
                        is_pub: true,
                        is_test: false,
                        is_extern: false,
                        type_params: vec![],
                        cap_params: vec![],
                        params: vec![
                            ParamInfo {
                                mode: ParamMode::Borrow,
                                name: Some("self".into()),
                                ty: Ty::Prim(target),
                                is_self: true,
                            },
                            ParamInfo {
                                mode: ParamMode::Borrow,
                                name: Some("rhs".into()),
                                ty: Ty::Prim(target),
                                is_self: false,
                            },
                        ],
                        ret: RetTy::pure(Ty::Named {
                            name: "Option".into(),
                            args: vec![Ty::Prim(target)],
                        }),
                        uses: vec![],
                        has_uses_clause: false,
                        span: sp.clone(),
                    },
                );
            }
        }

        // Standard environment caps not yet in phase0a_prelude.faro
        for extra_cap in ["Fs", "Net"] {
            self.caps.entry(extra_cap.into()).or_insert_with(|| CapInfo {
                name: extra_cap.into(),
                ops: HashMap::new(),
                alias_targets: None,
                span: sp.clone(),
            });
        }

        // Builtin PanicInfo struct for @panic_handler
        self.structs.entry("PanicInfo".into()).or_insert_with(|| StructInfo {
            name: "PanicInfo".into(),
            module_id: "<prelude>".into(),
            is_pub: true,
            modifier: StructMod::View,
            is_repr_c: false,
            type_params: vec![],
            fields: vec![FieldInfo {
                is_pub: true,
                name: "message".into(),
                ty: Ty::Prim(PrimTy::Str),
                span: sp.clone(),
            }],
            span: sp.clone(),
        });

        // Builtin prelude assert(cond: bool)
        self.fns.insert(
            "assert".into(),
            FnInfo {
                name: "assert".into(),
                module_id: "<prelude>".into(),
                is_pub: true,
                is_test: false,
                is_extern: false,
                type_params: vec![],
                cap_params: vec![],
                params: vec![ParamInfo {
                    mode: ParamMode::Borrow,
                    name: Some("cond".into()),
                    ty: Ty::Prim(PrimTy::Bool),
                    is_self: false,
                }],
                ret: RetTy::unit(),
                uses: vec![],
                has_uses_clause: false,
                span: sp,
            },
        );
    }

    /// Two-pass declaration collection per file so forward references between structs/enums/fns resolve cleanly.
    pub fn collect_file(&mut self, module_id: &str, file: &File, diags: &mut Vec<Diagnostic>) {
        // Pass 1: register type names (structs, enums, caps, traits, type aliases)
        for item in &file.items {
            validate_attrs(&item.attrs, diags);
            match &item.kind {
                ItemKind::Struct(s) => {
                    if module_id != "<prelude>" && self.structs.contains_key(&s.name) {
                        diags.push(Diagnostic::error(
                            "E_DUPLICATE_DEF",
                            s.span.clone(),
                            format!("Duplicate struct definition `{}`.", s.name),
                        ));
                    }
                    let type_params = extract_type_params(&s.generics);
                    self.structs.insert(
                        s.name.clone(),
                        StructInfo {
                            name: s.name.clone(),
                            module_id: module_id.to_string(),
                            is_pub: item.is_pub,
                            modifier: s.modifier,
                            is_repr_c: has_repr_c(&item.attrs),
                            type_params,
                            fields: vec![],
                            span: s.span.clone(),
                        },
                    );
                }
                ItemKind::Enum(e) => {
                    if module_id != "<prelude>" && self.enums.contains_key(&e.name) {
                        diags.push(Diagnostic::error(
                            "E_DUPLICATE_DEF",
                            e.span.clone(),
                            format!("Duplicate enum definition `{}`.", e.name),
                        ));
                    }
                    self.enums.insert(
                        e.name.clone(),
                        EnumInfo {
                            name: e.name.clone(),
                            module_id: module_id.to_string(),
                            is_pub: item.is_pub,
                            type_params: extract_type_params(&e.generics),
                            variants: BTreeMap::new(),
                            span: e.span.clone(),
                        },
                    );
                }
                ItemKind::Cap(c) => {
                    self.caps.insert(
                        c.name.clone(),
                        CapInfo {
                            name: c.name.clone(),
                            ops: HashMap::new(),
                            alias_targets: match &c.body {
                                CapBody::Alias(paths) => Some(
                                    paths
                                        .iter()
                                        .map(|p| p.segments.join("."))
                                        .collect(),
                                ),
                                CapBody::Ops(_) => None,
                            },
                            span: c.span.clone(),
                        },
                    );
                }
                ItemKind::Trait(t) => {
                    self.traits.insert(
                        t.name.clone(),
                        TraitInfo {
                            name: t.name.clone(),
                            type_params: extract_type_params(&t.generics),
                            methods: HashMap::new(),
                            span: t.span.clone(),
                        },
                    );
                }
                ItemKind::TypeAlias(ta) => {
                    let tps = extract_type_params(&ta.generics);
                    let resolved = self.resolve_type_expr(&ta.ty, &tps, diags);
                    self.type_aliases.insert(
                        ta.name.clone(),
                        TypeAliasInfo {
                            name: ta.name.clone(),
                            type_params: tps,
                            ty: resolved,
                            span: ta.span.clone(),
                        },
                    );
                }
                _ => {}
            }
        }

        // Pass 2: populate fields, variants, signatures, impls, consts, statics, externs, inline mods
        for item in &file.items {
            match &item.kind {
                ItemKind::Struct(s) => {
                    let tps = extract_type_params(&s.generics);
                    let mut fields = Vec::new();
                    for member in &s.members {
                        if let StructMember::Field(f) = member {
                            let ty = self.resolve_type_expr(&f.ty, &tps, diags);
                            fields.push(FieldInfo {
                                is_pub: f.is_pub,
                                name: f.name.clone(),
                                ty,
                                span: f.span.clone(),
                            });
                        }
                    }
                    if let Some(info) = self.structs.get_mut(&s.name) {
                        info.fields = fields;
                    }
                }
                ItemKind::Enum(e) => {
                    let tps = extract_type_params(&e.generics);
                    let mut variants = BTreeMap::new();
                    for v in &e.variants {
                        let payload = v
                            .payload
                            .iter()
                            .map(|t| self.resolve_type_expr(t, &tps, diags))
                            .collect();
                        variants.insert(v.name.clone(), payload);
                    }
                    if let Some(info) = self.enums.get_mut(&e.name) {
                        info.variants = variants;
                    }
                }
                ItemKind::Fn(f) => {
                    let is_test = item.attrs.iter().any(|a| a.name == "test");
                    if !item.is_pub && f.sig.has_uses_clause && module_id != "<prelude>" {
                        diags.push(Diagnostic::error(
                            "E_PRIVATE_FN_USES",
                            f.sig.span.clone(),
                            format!(
                                "Private function `{}` must omit `uses [...]`; capabilities are inferred per module.",
                                f.sig.name
                            ),
                        ));
                    }
                    let info = self.build_fn_info(module_id, item.is_pub, is_test, false, &f.sig, None, &[], diags);
                    if module_id != "<prelude>" && self.fns.contains_key(&info.name) {
                        diags.push(Diagnostic::error(
                            "E_DUPLICATE_DEF",
                            info.span.clone(),
                            format!("Duplicate function definition `{}`.", info.name),
                        ));
                    }
                    self.fns.insert(info.name.clone(), info);
                }
                ItemKind::Cap(c) => {
                    if let CapBody::Ops(sigs) = &c.body {
                        let mut ops = HashMap::new();
                        for sig in sigs {
                            let mut op_info = self.build_fn_info(
                                module_id,
                                true,
                                false,
                                false,
                                sig,
                                Some(Ty::Named {
                                    name: c.name.clone(),
                                    args: vec![],
                                }),
                                &[],
                                diags,
                            );
                            if !op_info.uses.contains(&c.name) {
                                op_info.uses.push(c.name.clone());
                            }
                            ops.insert(op_info.name.clone(), op_info);
                        }
                        if let Some(cap) = self.caps.get_mut(&c.name) {
                            cap.ops = ops;
                        }
                    }
                }
                ItemKind::Trait(t) => {
                    let tps = extract_type_params(&t.generics);
                    let mut methods = HashMap::new();
                    for sig in &t.methods {
                        let minfo = self.build_fn_info(
                            module_id,
                            true,
                            false,
                            false,
                            sig,
                            Some(Ty::TypeParam("Self".into())),
                            &tps,
                            diags,
                        );
                        methods.insert(minfo.name.clone(), minfo);
                    }
                    if let Some(tr) = self.traits.get_mut(&t.name) {
                        tr.methods = methods;
                    }
                }
                ItemKind::Impl(imp) => {
                    let impl_tps = extract_type_params(&imp.generics);
                    let self_ty_ast = imp.for_type.as_ref().unwrap_or(&imp.target_or_trait);
                    let self_ty = self.resolve_type_expr(self_ty_ast, &impl_tps, diags);
                    let recv_name = type_head_name(&self_ty);
                    for m in &imp.methods {
                        validate_attrs(&m.attrs, diags);
                        let minfo = self.build_fn_info(
                            module_id,
                            m.is_pub,
                            false,
                            false,
                            &m.func.sig,
                            Some(self_ty.clone()),
                            &impl_tps,
                            diags,
                        );
                        if let Some(ref rname) = recv_name {
                            self.methods
                                .insert((rname.clone(), minfo.name.clone()), minfo);
                        }
                    }
                }
                ItemKind::Const(c) => {
                    let ty = self.resolve_type_expr(&c.ty, &[], diags);
                    self.consts.insert(
                        c.name.clone(),
                        ConstInfo {
                            name: c.name.clone(),
                            ty,
                            span: c.span.clone(),
                        },
                    );
                }
                ItemKind::Static(s) => {
                    let ty = self.resolve_type_expr(&s.ty, &[], diags);
                    self.statics.insert(
                        s.name.clone(),
                        StaticInfo {
                            name: s.name.clone(),
                            is_mut: s.is_mut,
                            ty,
                            span: s.span.clone(),
                        },
                    );
                }
                ItemKind::Extern(ext) => {
                    for sig in &ext.sigs {
                        let finfo =
                            self.build_fn_info(module_id, false, false, true, sig, None, &[], diags);
                        self.fns.insert(finfo.name.clone(), finfo);
                    }
                }
                ItemKind::Mod(m) => {
                    if let Some(items) = &m.items {
                        for sub in items {
                            if let ItemKind::Fn(f) = &sub.kind {
                                let finfo = self.build_fn_info(
                                    &format!("{module_id}::{}", m.name),
                                    sub.is_pub,
                                    false,
                                    false,
                                    &f.sig,
                                    None,
                                    &[],
                                    diags,
                                );
                                self.mod_fns
                                    .insert((m.name.clone(), finfo.name.clone()), finfo);
                            }
                        }
                    }
                }
                ItemKind::TypeAlias(_) | ItemKind::Use(_) | ItemKind::Comptime(_) => {}
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn build_fn_info(
        &self,
        module_id: &str,
        is_pub: bool,
        is_test: bool,
        is_extern: bool,
        sig: &FnSig,
        self_ty: Option<Ty>,
        outer_tps: &[String],
        diags: &mut Vec<Diagnostic>,
    ) -> FnInfo {
        let mut type_params: Vec<String> = outer_tps.to_vec();
        let mut cap_params = Vec::new();
        for gp in &sig.generics {
            match gp {
                GenericParam::Type { name, .. } => type_params.push(name.clone()),
                GenericParam::Cap { name, .. } => cap_params.push(name.clone()),
            }
        }

        let mut params = Vec::new();
        for p in &sig.params {
            match p {
                Param::SelfParam { mode, .. } => {
                    params.push(ParamInfo {
                        mode: *mode,
                        name: Some("self".into()),
                        ty: self_ty.clone().unwrap_or(Ty::Error),
                        is_self: true,
                    });
                }
                Param::Named {
                    mode,
                    name,
                    ty,
                    span,
                } => {
                    if module_id != "<prelude>" {
                        check_reserved_shadow(name, span, false, diags);
                    }
                    let resolved = self.resolve_type_expr(ty, &type_params, diags);
                    params.push(ParamInfo {
                        mode: *mode,
                        name: Some(name.clone()),
                        ty: resolved,
                        is_self: false,
                    });
                }
            }
        }

        let ret = self.resolve_ret_type(&sig.ret, &type_params, diags);
        let uses = sig.uses.iter().map(|p| p.segments.join(".")).collect();

        FnInfo {
            name: sig.name.clone(),
            module_id: module_id.to_string(),
            is_pub,
            is_test,
            is_extern,
            type_params,
            cap_params,
            params,
            ret,
            uses,
            has_uses_clause: sig.has_uses_clause,
            span: sig.span.clone(),
        }
    }

    pub fn resolve_ret_type(
        &self,
        ret: &Option<RetType>,
        type_params: &[String],
        diags: &mut Vec<Diagnostic>,
    ) -> RetTy {
        let Some(ret) = ret else {
            return RetTy::unit();
        };
        let ty = self.resolve_type_expr(&ret.ty, type_params, diags);
        let mut errors = BTreeSet::new();
        for ep in &ret.errors {
            let name = ep.segments.join(".");
            if !self.enums.contains_key(&name) {
                diags.push(Diagnostic::error(
                    "E_ERROR_NOT_ENUM",
                    ep.span.clone(),
                    format!("Error set member `{name}` must be an `enum`."),
                ));
            }
            errors.insert(name);
        }
        RetTy { ty, errors }
    }

    pub fn resolve_type_expr(
        &self,
        ty: &TypeExpr,
        type_params: &[String],
        diags: &mut Vec<Diagnostic>,
    ) -> Ty {
        match ty {
            TypeExpr::Error(_) => Ty::Error,
            TypeExpr::Static { inner, .. } => {
                let inner_ty = self.resolve_type_expr(inner, type_params, diags);
                match inner_ty {
                    Ty::Prim(PrimTy::Str) => Ty::Prim(PrimTy::StaticStr),
                    Ty::Named { name, args } if name == "Slice" => Ty::Named {
                        name: "StaticSlice".into(),
                        args,
                    },
                    other => other,
                }
            }
            TypeExpr::Tuple { elems, .. } => match elems.len() {
                0 => Ty::Prim(PrimTy::Unit),
                1 => self.resolve_type_expr(&elems[0], type_params, diags),
                _ => Ty::Tuple(
                    elems
                        .iter()
                        .map(|e| self.resolve_type_expr(e, type_params, diags))
                        .collect(),
                ),
            },
            TypeExpr::Array { elem, len, .. } => {
                let elem_ty = self.resolve_type_expr(elem, type_params, diags);
                let n = eval_const_usize(len).unwrap_or(0);
                Ty::Array(Box::new(elem_ty), n)
            }
            TypeExpr::Fn {
                params, ret, uses, ..
            } => {
                let ps = params
                    .iter()
                    .map(|p| (p.mode, self.resolve_type_expr(&p.ty, type_params, diags)))
                    .collect();
                let r = match ret {
                    Some(rt) => self.resolve_ret_type(&Some((**rt).clone()), type_params, diags),
                    None => RetTy::unit(),
                };
                Ty::Fn {
                    params: ps,
                    ret: Box::new(r),
                    uses: uses.iter().map(|u| u.segments.join(".")).collect(),
                }
            }
            TypeExpr::Named { path, args, span } => {
                let name = path.segments.join(".");
                if name == "<error>" {
                    return Ty::Error;
                }
                if type_params.contains(&name) || name == "Self" {
                    return Ty::TypeParam(name);
                }
                if let Some(p) = PrimTy::from_name(&name) {
                    return Ty::Prim(p);
                }
                let resolved_args: Vec<Ty> = args
                    .iter()
                    .map(|a| self.resolve_type_expr(a, type_params, diags))
                    .collect();
                if let Some(alias) = self.type_aliases.get(&name) {
                    let mut map = HashMap::new();
                    for (tp, arg) in alias.type_params.iter().zip(resolved_args.iter()) {
                        map.insert(tp.clone(), arg.clone());
                    }
                    return alias.ty.subst(&map);
                }
                if !self.structs.contains_key(&name)
                    && !self.enums.contains_key(&name)
                    && !self.traits.contains_key(&name)
                    && !self.caps.contains_key(&name)
                {
                    diags.push(Diagnostic::error(
                        "E_UNKNOWN_TYPE",
                        span.clone(),
                        format!("Unknown type `{name}`."),
                    ));
                    return Ty::Error;
                }
                Ty::Named {
                    name,
                    args: resolved_args,
                }
            }
        }
    }

    pub fn lookup_method(&self, receiver_type_name: &str, method: &str) -> Option<&FnInfo> {
        self.methods
            .get(&(receiver_type_name.to_string(), method.to_string()))
    }

    pub fn lookup_cap_op(&self, cap_name: &str, op: &str) -> Option<&FnInfo> {
        self.caps.get(cap_name).and_then(|c| c.ops.get(op))
    }

    pub fn expand_cap_alias(&self, cap_name: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut visited = BTreeSet::new();
        self.expand_cap_rec(cap_name, &mut visited, &mut out);
        out
    }

    fn expand_cap_rec(&self, name: &str, visited: &mut BTreeSet<String>, out: &mut Vec<String>) {
        if !visited.insert(name.to_string()) {
            return;
        }
        if let Some(cap) = self.caps.get(name) {
            if let Some(targets) = &cap.alias_targets {
                for t in targets {
                    self.expand_cap_rec(t, visited, out);
                }
                return;
            }
        }
        out.push(name.to_string());
    }
}

fn extract_type_params(generics: &[GenericParam]) -> Vec<String> {
    generics
        .iter()
        .filter_map(|g| match g {
            GenericParam::Type { name, .. } => Some(name.clone()),
            GenericParam::Cap { .. } => None,
        })
        .collect()
}

pub fn type_head_name(ty: &Ty) -> Option<String> {
    match ty {
        Ty::Prim(p) => Some(p.name().to_string()),
        Ty::Named { name, .. } => Some(name.clone()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use faro_syntax::parse_file;

    #[test]
    fn prelude_loads_builtins_and_ui_module() {
        let table = SymbolTable::with_prelude();
        assert!(table.structs.contains_key("Vec"));
        assert!(table.structs.contains_key("Store"));
        assert!(table.structs.contains_key("Mmio"));
        assert!(table.enums.contains_key("Option"));
        assert!(table.caps.contains_key("Clock"));
        assert!(table.caps.contains_key("Hardware"));
        assert!(table.caps.contains_key("Ui"));
        assert!(table.mod_fns.contains_key(&("ui".into(), "vstack".into())));
        assert!(table.methods.contains_key(&("Vec".into(), "with_capacity".into())));
        assert!(table.methods.contains_key(&("u64".into(), "from_u32".into())));
        assert!(table.methods.contains_key(&("i32".into(), "to_string".into())));
    }

    #[test]
    fn rejects_unknown_attribute_private_fn_uses_and_reserved_param_shadow() {
        let src = "@custom_attr\npub fn a(Some: u64) {}\nfn priv_bad() uses [Alloc] {}\n";
        let parsed = parse_file("t.faro", src);
        assert!(parsed.diagnostics.is_empty());
        let mut table = SymbolTable::with_prelude();
        let mut diags = Vec::new();
        table.collect_file("t.faro", &parsed.file, &mut diags);
        let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_UNKNOWN_ATTR"), "{codes:?}");
        assert!(codes.contains(&"E_RESERVED_NAME_SHADOWED"), "{codes:?}");
        assert!(codes.contains(&"E_PRIVATE_FN_USES"), "{codes:?}");
    }

    #[test]
    fn expands_capability_aliases() {
        let src = "pub cap Db {}\npub cap Backend = [Alloc, Async, Db]\n";
        let parsed = parse_file("c.faro", src);
        let mut table = SymbolTable::with_prelude();
        let mut diags = Vec::new();
        table.collect_file("c.faro", &parsed.file, &mut diags);
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(table.expand_cap_alias("Backend"), vec!["Alloc", "Async", "Db"]);
    }
}
```

- [ ] **Step 4: Run tests to verify GREEN**

Run: `RUSTFLAGS="-D warnings" cargo test -p faro-types`
Expected: `test result: ok. 6 passed; 0 failed`.

- [ ] **Step 5: Commit**

```bash
git add crates/faro-types/src/lib.rs crates/faro-types/src/symbols.rs
git commit -m "feat(types): add symbol table, prelude loader, closed attrs, and reserved-name checks"
```

---

### Task 3: Value-Form & Structural Property Classifier (`value_form.rs`)

**Files:**
- Create: `crates/faro-types/src/value_form.rs`
- Modify: `crates/faro-types/src/lib.rs` (export `pub mod value_form;`)

**Interfaces:**
- Consumes: `faro_types::ty::{PrimTy, Ty, TypeProperties, ValueForm}`, `faro_types::symbols::SymbolTable`, `faro_syntax::ast::StructMod`, `faro_diag::{Diagnostic, PatchEdit, VerifiedPatch}`
- Produces: `faro_types::value_form`:
  - `classify_ty(ty: &Ty, symbols: &SymbolTable) -> TypeProperties`
  - `validate_type_definitions(symbols: &SymbolTable, diags: &mut Vec<Diagnostic>) -> HashMap<String, TypeProperties>` (emits `E_VIEW_IN_NON_VIEW`, `E_UNIQUE_IN_NON_UNIQUE`, `E_SHARED_NOT_IMMUTABLE`, `E_RECURSIVE_TYPE`)
  - `check_shared_arg(inner: &Ty, span: &Span, symbols: &SymbolTable, diags: &mut Vec<Diagnostic>)`

- [ ] **Step 1: Add `pub mod value_form;` to `crates/faro-types/src/lib.rs` and write failing tests in `crates/faro-types/src/value_form.rs`**

Update `crates/faro-types/src/lib.rs`:

```rust
pub mod symbols;
pub mod ty;
pub mod value_form;
```

Create `crates/faro-types/src/value_form.rs` with stub + tests:

```rust
use crate::symbols::SymbolTable;
use crate::ty::{PrimTy, Ty, TypeProperties, ValueForm};
use faro_diag::{Diagnostic, Span};
use faro_syntax::ast::StructMod;
use std::collections::{HashMap, HashSet};

pub fn classify_ty(_ty: &Ty, _symbols: &SymbolTable) -> TypeProperties {
    todo!()
}

pub fn validate_type_definitions(
    _symbols: &SymbolTable,
    _diags: &mut Vec<Diagnostic>,
) -> HashMap<String, TypeProperties> {
    todo!()
}

pub fn check_shared_arg(
    _inner: &Ty,
    _span: &Span,
    _symbols: &SymbolTable,
    _diags: &mut Vec<Diagnostic>,
) {
    todo!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use faro_syntax::parse_file;

    #[test]
    fn classifies_all_five_value_forms_and_sendable() {
        let src = r#"
pub struct Point { pub x: u64, pub y: u64 }
pub struct User { pub id: u64, pub name: String }
pub struct Bag { pub items: Vec<u64> }
pub unique struct Token { pub id: u64 }
pub view struct Word { pub text: str }
"#;
        let parsed = parse_file("vf.faro", src);
        let mut table = SymbolTable::with_prelude();
        let mut diags = Vec::new();
        table.collect_file("vf.faro", &parsed.file, &mut diags);
        let props = validate_type_definitions(&table, &mut diags);
        assert!(diags.is_empty(), "{diags:?}");

        assert_eq!(props["Point"].form, ValueForm::Trivial);
        assert!(props["Point"].sendable && props["Point"].structural_eq);
        assert_eq!(props["User"].form, ValueForm::Shared);
        assert!(props["User"].sendable && props["User"].deeply_immutable);
        assert_eq!(props["Bag"].form, ValueForm::Owned);
        assert_eq!(props["Token"].form, ValueForm::Unique);
        assert!(!props["Token"].structural_eq);
        assert_eq!(props["Word"].form, ValueForm::View);

        let sig = classify_ty(
            &Ty::Named {
                name: "Signal".into(),
                args: vec![Ty::Prim(PrimTy::I32)],
            },
            &table,
        );
        assert_eq!(sig.form, ValueForm::Trivial);
        assert!(!sig.sendable);

        let opt_word = classify_ty(
            &Ty::Named {
                name: "Option".into(),
                args: vec![Ty::Named {
                    name: "Word".into(),
                    args: vec![],
                }],
            },
            &table,
        );
        assert_eq!(opt_word.form, ValueForm::View);
    }

    #[test]
    fn rejects_view_in_non_view_unique_in_non_unique_and_mutable_in_shared() {
        let src = r#"
pub struct BadCache { key: str }
pub unique struct HandleRes { id: u64 }
pub struct BadWrapper { r: HandleRes }
pub struct BadShared { s: Shared<Atomic<u64>> }
"#;
        let parsed = parse_file("bad_vf.faro", src);
        let mut table = SymbolTable::with_prelude();
        let mut diags = Vec::new();
        table.collect_file("bad_vf.faro", &parsed.file, &mut diags);
        validate_type_definitions(&table, &mut diags);
        let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_VIEW_IN_NON_VIEW"), "{codes:?}");
        assert!(codes.contains(&"E_UNIQUE_IN_NON_UNIQUE"), "{codes:?}");
        assert!(codes.contains(&"E_SHARED_NOT_IMMUTABLE"), "{codes:?}");
    }
}
```

- [ ] **Step 2: Run test to verify RED**

Run: `cargo test -p faro-types`
Expected: FAIL with `not yet implemented`.

- [ ] **Step 3: Implement full `crates/faro-types/src/value_form.rs`**

Replace `crates/faro-types/src/value_form.rs` with:

```rust
use crate::symbols::SymbolTable;
use crate::ty::{PrimTy, Ty, TypeProperties, ValueForm};
use faro_diag::{Diagnostic, JsonValue, Span};
use faro_syntax::ast::StructMod;
use std::collections::{HashMap, HashSet};

fn combine_forms(a: ValueForm, b: ValueForm) -> ValueForm {
    use ValueForm::*;
    match (a, b) {
        (Unique, _) | (_, Unique) => Unique,
        (View, _) | (_, View) => View,
        (Owned, _) | (_, Owned) => Owned,
        (Shared, _) | (_, Shared) => Shared,
        (Trivial, Trivial) => Trivial,
    }
}

fn trivial_props() -> TypeProperties {
    TypeProperties {
        form: ValueForm::Trivial,
        sendable: true,
        deeply_immutable: true,
        structural_eq: true,
    }
}

pub fn classify_ty(ty: &Ty, symbols: &SymbolTable) -> TypeProperties {
    let mut visiting = HashSet::new();
    classify_rec(ty, symbols, &mut visiting)
}

fn classify_rec(
    ty: &Ty,
    symbols: &SymbolTable,
    visiting: &mut HashSet<String>,
) -> TypeProperties {
    match ty {
        Ty::Error | Ty::IntVar | Ty::FloatVar | Ty::StrLit | Ty::Range(_) => trivial_props(),
        Ty::TypeParam(_) => TypeProperties {
            form: ValueForm::Owned,
            sendable: true,
            deeply_immutable: true,
            structural_eq: true,
        },
        Ty::Prim(p) => match p {
            PrimTy::Str => TypeProperties {
                form: ValueForm::View,
                sendable: true,
                deeply_immutable: true,
                structural_eq: true,
            },
            PrimTy::String => TypeProperties {
                form: ValueForm::Shared,
                sendable: true,
                deeply_immutable: true,
                structural_eq: true,
            },
            PrimTy::F32 | PrimTy::F64 => TypeProperties {
                form: ValueForm::Trivial,
                sendable: true,
                deeply_immutable: true,
                structural_eq: false,
            },
            _ => trivial_props(),
        },
        Ty::Tuple(elems) => {
            let mut acc = trivial_props();
            for e in elems {
                let p = classify_rec(e, symbols, visiting);
                acc.form = combine_forms(acc.form, p.form);
                acc.sendable &= p.sendable;
                acc.deeply_immutable &= p.deeply_immutable;
                acc.structural_eq &= p.structural_eq;
            }
            acc
        }
        Ty::Array(elem, _) => classify_rec(elem, symbols, visiting),
        Ty::Fn { .. } => TypeProperties {
            form: ValueForm::Shared,
            sendable: true,
            deeply_immutable: true,
            structural_eq: false,
        },
        Ty::Named { name, args } => {
            // Built-in generic primitives with fixed value-form semantics (§4.1, §4.6, §7.3)
            match name.as_str() {
                "StaticSlice" => {
                    let inner = args.first().map(|a| classify_rec(a, symbols, visiting));
                    return TypeProperties {
                        form: ValueForm::Trivial,
                        sendable: inner.map_or(true, |p| p.sendable),
                        deeply_immutable: true,
                        structural_eq: inner.map_or(true, |p| p.structural_eq),
                    };
                }
                "Slice" | "Ref" => {
                    let inner = args.first().map(|a| classify_rec(a, symbols, visiting));
                    return TypeProperties {
                        form: ValueForm::View,
                        sendable: inner.map_or(true, |p| p.sendable),
                        deeply_immutable: false,
                        structural_eq: inner.map_or(true, |p| p.structural_eq),
                    };
                }
                "MutSlice" | "MutRef" => {
                    let inner = args.first().map(|a| classify_rec(a, symbols, visiting));
                    return TypeProperties {
                        form: ValueForm::View,
                        sendable: inner.map_or(true, |p| p.sendable),
                        deeply_immutable: false,
                        structural_eq: false,
                    };
                }
                "Shared" => {
                    let inner = args.first().map(|a| classify_rec(a, symbols, visiting));
                    return TypeProperties {
                        form: ValueForm::Shared,
                        sendable: true,
                        deeply_immutable: true,
                        structural_eq: inner.map_or(true, |p| p.structural_eq),
                    };
                }
                "Vec" | "Map" | "Store" => {
                    let mut acc = TypeProperties {
                        form: ValueForm::Owned,
                        sendable: true,
                        deeply_immutable: true,
                        structural_eq: true,
                    };
                    for a in args {
                        let p = classify_rec(a, symbols, visiting);
                        acc.form = combine_forms(acc.form, p.form);
                        acc.sendable &= p.sendable;
                        acc.deeply_immutable &= p.deeply_immutable;
                        acc.structural_eq &= p.structural_eq;
                    }
                    return acc;
                }
                "Handle" | "Ptr" | "MutPtr" | "Volatile" => {
                    return trivial_props();
                }
                "Signal" => {
                    return TypeProperties {
                        form: ValueForm::Trivial,
                        sendable: false,
                        deeply_immutable: true,
                        structural_eq: true,
                    };
                }
                "Atomic" => {
                    return TypeProperties {
                        form: ValueForm::Owned,
                        sendable: true,
                        deeply_immutable: false,
                        structural_eq: false,
                    };
                }
                "Mmio" => {
                    return TypeProperties {
                        form: ValueForm::Unique,
                        sendable: true,
                        deeply_immutable: false,
                        structural_eq: false,
                    };
                }
                "View" => {
                    return TypeProperties {
                        form: ValueForm::Shared,
                        sendable: false,
                        deeply_immutable: true,
                        structural_eq: false,
                    };
                }
                _ => {}
            }

            if !visiting.insert(name.clone()) {
                return trivial_props();
            }

            let result = if let Some(s) = symbols.structs.get(name) {
                let mut subst_map = HashMap::new();
                for (tp, arg) in s.type_params.iter().zip(args.iter()) {
                    subst_map.insert(tp.clone(), arg.clone());
                }
                let mut acc = match s.modifier {
                    StructMod::Unique => TypeProperties {
                        form: ValueForm::Unique,
                        sendable: true,
                        deeply_immutable: false,
                        structural_eq: false,
                    },
                    StructMod::View => TypeProperties {
                        form: ValueForm::View,
                        sendable: true,
                        deeply_immutable: false,
                        structural_eq: true,
                    },
                    StructMod::None => trivial_props(),
                };
                for f in &s.fields {
                    let fty = f.ty.subst(&subst_map);
                    let fp = classify_rec(&fty, symbols, visiting);
                    acc.form = combine_forms(acc.form, fp.form);
                    acc.sendable &= fp.sendable;
                    acc.deeply_immutable &= fp.deeply_immutable;
                    acc.structural_eq &= fp.structural_eq;
                }
                if acc.form == ValueForm::Unique {
                    acc.structural_eq = false;
                    acc.deeply_immutable = false;
                }
                acc
            } else if let Some(e) = symbols.enums.get(name) {
                let mut subst_map = HashMap::new();
                for (tp, arg) in e.type_params.iter().zip(args.iter()) {
                    subst_map.insert(tp.clone(), arg.clone());
                }
                let mut acc = trivial_props();
                for payload in e.variants.values() {
                    for pty in payload {
                        let inst = pty.subst(&subst_map);
                        let pp = classify_rec(&inst, symbols, visiting);
                        acc.form = combine_forms(acc.form, pp.form);
                        acc.sendable &= pp.sendable;
                        acc.deeply_immutable &= pp.deeply_immutable;
                        acc.structural_eq &= pp.structural_eq;
                    }
                }
                acc
            } else {
                trivial_props()
            };

            visiting.remove(name);
            result
        }
    }
}

pub fn check_shared_arg(
    inner: &Ty,
    span: &Span,
    symbols: &SymbolTable,
    diags: &mut Vec<Diagnostic>,
) {
    let props = classify_ty(inner, symbols);
    if !props.deeply_immutable || props.form == ValueForm::Unique || props.form == ValueForm::View {
        diags.push(
            Diagnostic::error(
                "E_SHARED_NOT_IMMUTABLE",
                span.clone(),
                format!(
                    "`Shared<{}>` requires a deeply immutable type (no `unique`, `view`, `Atomic`, or locks).",
                    inner.display()
                ),
            )
            .with_context("inner_type", JsonValue::Str(inner.display())),
        );
    }
}

fn check_nested_shared(ty: &Ty, span: &Span, symbols: &SymbolTable, diags: &mut Vec<Diagnostic>) {
    match ty {
        Ty::Named { name, args } => {
            if name == "Shared" {
                if let Some(inner) = args.first() {
                    check_shared_arg(inner, span, symbols, diags);
                }
            }
            for a in args {
                check_nested_shared(a, span, symbols, diags);
            }
        }
        Ty::Tuple(elems) => {
            for e in elems {
                check_nested_shared(e, span, symbols, diags);
            }
        }
        Ty::Array(elem, _) => check_nested_shared(elem, span, symbols, diags),
        _ => {}
    }
}

fn check_recursive_struct(
    start: &str,
    cur: &str,
    symbols: &SymbolTable,
    seen: &mut HashSet<String>,
) -> bool {
    let Some(s) = symbols.structs.get(cur) else {
        return false;
    };
    for f in &s.fields {
        if let Ty::Named { name, .. } = &f.ty {
            if name == start {
                return true;
            }
            if seen.insert(name.clone()) && check_recursive_struct(start, name, symbols, seen) {
                return true;
            }
        }
    }
    false
}

pub fn validate_type_definitions(
    symbols: &SymbolTable,
    diags: &mut Vec<Diagnostic>,
) -> HashMap<String, TypeProperties> {
    let mut out = HashMap::new();

    for (name, s) in &symbols.structs {
        if s.module_id == "<prelude>" {
            out.insert(
                name.clone(),
                classify_ty(
                    &Ty::Named {
                        name: name.clone(),
                        args: vec![],
                    },
                    symbols,
                ),
            );
            continue;
        }

        let mut seen = HashSet::new();
        if check_recursive_struct(name, name, symbols, &mut seen) {
            diags.push(Diagnostic::error(
                "E_RECURSIVE_TYPE",
                s.span.clone(),
                format!("Recursive value struct `{name}` has infinite size; use `Store<T>` + `Handle<T>` or `Shared<T>`."),
            ));
        }

        for f in &s.fields {
            check_nested_shared(&f.ty, &f.span, symbols, diags);
            let fprops = classify_ty(&f.ty, symbols);
            if fprops.form == ValueForm::View && s.modifier != StructMod::View {
                diags.push(
                    Diagnostic::error(
                        "E_VIEW_IN_NON_VIEW",
                        f.span.clone(),
                        format!(
                            "Non-view struct `{name}` cannot store view field `{}: {}`; change to `String`/`static str` or declare `view struct {name}`.",
                            f.name,
                            f.ty.display()
                        ),
                    )
                    .with_context("struct", JsonValue::Str(name.clone()))
                    .with_context("field", JsonValue::Str(f.name.clone())),
                );
            }
            if fprops.form == ValueForm::Unique && s.modifier != StructMod::Unique {
                diags.push(
                    Diagnostic::error(
                        "E_UNIQUE_IN_NON_UNIQUE",
                        f.span.clone(),
                        format!(
                            "Struct `{name}` contains unique field `{}: {}` and must be declared `unique struct {name}`.",
                            f.name,
                            f.ty.display()
                        ),
                    )
                    .with_context("struct", JsonValue::Str(name.clone()))
                    .with_context("field", JsonValue::Str(f.name.clone())),
                );
            }
        }

        out.insert(
            name.clone(),
            classify_ty(
                &Ty::Named {
                    name: name.clone(),
                    args: vec![],
                },
                symbols,
            ),
        );
    }

    for name in symbols.enums.keys() {
        out.insert(
            name.clone(),
            classify_ty(
                &Ty::Named {
                    name: name.clone(),
                    args: vec![],
                },
                symbols,
            ),
        );
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use faro_syntax::parse_file;

    #[test]
    fn classifies_all_five_value_forms_and_sendable() {
        let src = r#"
pub struct Point { pub x: u64, pub y: u64 }
pub struct User { pub id: u64, pub name: String }
pub struct Bag { pub items: Vec<u64> }
pub unique struct Token { pub id: u64 }
pub view struct Word { pub text: str }
"#;
        let parsed = parse_file("vf.faro", src);
        let mut table = SymbolTable::with_prelude();
        let mut diags = Vec::new();
        table.collect_file("vf.faro", &parsed.file, &mut diags);
        let props = validate_type_definitions(&table, &mut diags);
        assert!(diags.is_empty(), "{diags:?}");

        assert_eq!(props["Point"].form, ValueForm::Trivial);
        assert!(props["Point"].sendable && props["Point"].structural_eq);
        assert_eq!(props["User"].form, ValueForm::Shared);
        assert!(props["User"].sendable && props["User"].deeply_immutable);
        assert_eq!(props["Bag"].form, ValueForm::Owned);
        assert_eq!(props["Token"].form, ValueForm::Unique);
        assert!(!props["Token"].structural_eq);
        assert_eq!(props["Word"].form, ValueForm::View);

        let sig = classify_ty(
            &Ty::Named {
                name: "Signal".into(),
                args: vec![Ty::Prim(PrimTy::I32)],
            },
            &table,
        );
        assert_eq!(sig.form, ValueForm::Trivial);
        assert!(!sig.sendable);

        let opt_word = classify_ty(
            &Ty::Named {
                name: "Option".into(),
                args: vec![Ty::Named {
                    name: "Word".into(),
                    args: vec![],
                }],
            },
            &table,
        );
        assert_eq!(opt_word.form, ValueForm::View);
    }

    #[test]
    fn rejects_view_in_non_view_unique_in_non_unique_and_mutable_in_shared() {
        let src = r#"
pub struct BadCache { key: str }
pub unique struct HandleRes { id: u64 }
pub struct BadWrapper { r: HandleRes }
pub struct BadShared { s: Shared<Atomic<u64>> }
"#;
        let parsed = parse_file("bad_vf.faro", src);
        let mut table = SymbolTable::with_prelude();
        let mut diags = Vec::new();
        table.collect_file("bad_vf.faro", &parsed.file, &mut diags);
        validate_type_definitions(&table, &mut diags);
        let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_VIEW_IN_NON_VIEW"), "{codes:?}");
        assert!(codes.contains(&"E_UNIQUE_IN_NON_UNIQUE"), "{codes:?}");
        assert!(codes.contains(&"E_SHARED_NOT_IMMUTABLE"), "{codes:?}");
    }

    #[test]
    fn rejects_direct_recursive_value_struct() {
        let src = "pub struct Node { next: Node }\n";
        let parsed = parse_file("rec.faro", src);
        let mut table = SymbolTable::with_prelude();
        let mut diags = Vec::new();
        table.collect_file("rec.faro", &parsed.file, &mut diags);
        validate_type_definitions(&table, &mut diags);
        assert!(diags.iter().any(|d| d.code == "E_RECURSIVE_TYPE"));
    }
}
```

- [ ] **Step 4: Run tests to verify GREEN**

Run: `RUSTFLAGS="-D warnings" cargo test -p faro-types`
Expected: `test result: ok. 9 passed; 0 failed`.

- [ ] **Step 5: Commit**

```bash
git add crates/faro-types/src/lib.rs crates/faro-types/src/value_form.rs
git commit -m "feat(types): add value-form, Sendable, and structural property classifier"
```

---

### Task 4: Core Type Checker — Expressions, Statements, Contextual Literals, Generics, `Ref`/`MutRef`/`Mmio` & Visibility (`checker.rs` Part 1)

**Files:**
- Create: `crates/faro-types/src/checker.rs`
- Modify: `crates/faro-types/src/lib.rs` (export `CheckUnit`, `TypeCheckOutput`, `check_files`, `check_single_file`)

**Interfaces:**
- Consumes: `faro_types::ty::*`, `faro_types::symbols::*`, `faro_types::value_form::*`, `faro_syntax::ast::*`, `faro_diag::Diagnostic`
- Produces:
  - `faro_types::CheckUnit<'a> { pub module_id: &'a str, pub file: &'a ast::File }`
  - `faro_types::TypeCheckOutput { pub symbols: SymbolTable, pub type_props: HashMap<String, TypeProperties>, pub expr_types: HashMap<(String, usize, usize), Ty>, pub diagnostics: Vec<Diagnostic> }`
  - `faro_types::check_files(units: &[CheckUnit<'_>]) -> TypeCheckOutput`
  - `faro_types::check_single_file(module_id: &str, file: &ast::File) -> TypeCheckOutput`

- [ ] **Step 1: Update `crates/faro-types/src/lib.rs` and write failing type-checker tests in `crates/faro-types/src/checker.rs`**

Update `crates/faro-types/src/lib.rs`:

```rust
pub mod checker;
pub mod symbols;
pub mod ty;
pub mod value_form;

use faro_diag::Diagnostic;
use faro_syntax::ast;
use std::collections::HashMap;

pub struct CheckUnit<'a> {
    pub module_id: &'a str,
    pub file: &'a ast::File,
}

#[derive(Debug, Clone)]
pub struct TypeCheckOutput {
    pub symbols: symbols::SymbolTable,
    pub type_props: HashMap<String, ty::TypeProperties>,
    pub expr_types: HashMap<(String, usize, usize), ty::Ty>,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn check_files(units: &[CheckUnit<'_>]) -> TypeCheckOutput {
    checker::check_files(units)
}

pub fn check_single_file(module_id: &str, file: &ast::File) -> TypeCheckOutput {
    check_files(&[CheckUnit { module_id, file }])
}
```

Create `crates/faro-types/src/checker.rs` stub with failing unit tests:

```rust
use crate::{CheckUnit, TypeCheckOutput};

pub fn check_files(_units: &[CheckUnit<'_>]) -> TypeCheckOutput {
    todo!()
}

#[cfg(test)]
mod tests {
    use crate::{check_files, check_single_file, CheckUnit};
    use faro_syntax::parse_file;

    #[test]
    fn contextual_literals_and_no_implicit_numeric_conversion() {
        let ok = "pub fn f(x: u32) -> u64 { let a: u64 = u64.from_u32(x)\n return a + 1 }\n";
        let p_ok = parse_file("ok.faro", ok);
        assert!(p_ok.diagnostics.is_empty());
        let r_ok = check_single_file("ok.faro", &p_ok.file);
        assert!(r_ok.diagnostics.is_empty(), "{:#?}", r_ok.diagnostics);

        let bad = "pub fn f(x: u32) -> u64 { return x }\n";
        let p_bad = parse_file("bad.faro", bad);
        let r_bad = check_single_file("bad.faro", &p_bad.file);
        assert!(r_bad.diagnostics.iter().any(|d| d.code == "E_TYPE_MISMATCH"));
    }

    #[test]
    fn rejects_string_plus_and_float_structural_eq() {
        let src = r#"
pub fn bad_ops(a: String, b: String, x: f64, y: f64) -> bool uses [Alloc] {
    let s = a + b
    return x == y
}
"#;
        let parsed = parse_file("ops.faro", src);
        let res = check_single_file("ops.faro", &parsed.file);
        let codes: Vec<&str> = res.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_NO_OP_OVERLOAD"), "{codes:?}");
        assert!(codes.contains(&"E_NO_STRUCTURAL_EQ"), "{codes:?}");
    }

    #[test]
    fn enforces_cross_module_pub_field_readonly_and_private_field_constructor() {
        let mod_a = "pub struct Acc { pub balance: u64, secret: u64 }\n";
        let mod_b = r#"
pub fn hack(inout a: Acc) {
    a.balance = 999
    let b = Acc(balance: 1, secret: 2)
}
"#;
        let pa = parse_file("a.faro", mod_a);
        let pb = parse_file("b.faro", mod_b);
        let res = check_files(&[
            CheckUnit { module_id: "a", file: &pa.file },
            CheckUnit { module_id: "b", file: &pb.file },
        ]);
        let codes: Vec<&str> = res.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_PUB_FIELD_READONLY"), "{codes:?}");
        assert!(codes.contains(&"E_STRUCT_PRIVATE_FIELD"), "{codes:?}");
    }

    #[test]
    fn supports_ref_projection_generic_store_and_mmio_volatile_only() {
        let src = r#"
pub struct Node { pub value: u64 }
pub fn read_node(store: Store<Node>, h: Handle<Node>) -> u64 {
    return match store.get(h) {
        Some(n) => n.value,
        None => 0,
    }
}
@repr(C)
pub struct Regs {
    data: Volatile<u8>,
    _pad: [u8; 3],
}
pub fn bad_mmio(regs: Mmio<Regs>) -> u8 uses [Hardware] {
    let x = regs._pad[0]
    return regs.data.read()
}
"#;
        let parsed = parse_file("proj.faro", src);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let res = check_single_file("proj.faro", &parsed.file);
        assert_eq!(res.diagnostics.len(), 1, "{:#?}", res.diagnostics);
        assert_eq!(res.diagnostics[0].code, "E_MMIO_NON_VOLATILE");
    }
}
```

- [ ] **Step 2: Run test to verify RED**

Run: `cargo test -p faro-types`
Expected: FAIL with `not yet implemented`.

- [ ] **Step 3: Implement `crates/faro-types/src/checker.rs` (Part 1 + hooks for Task 5)**

Replace `crates/faro-types/src/checker.rs` with the complete type-checker implementation covering expressions, statements, contextual literals, generics, closures, `Ref`/`MutRef`/`Mmio` projection, visibility, error sets, `match` exhaustiveness, and contracts (Task 5 will add comprehensive tests and tighten any edge cases for error sets, `match` exhaustiveness, and contract purity):

```rust
use crate::symbols::{check_reserved_shadow, type_head_name, FnInfo, SymbolTable};
use crate::ty::{PrimTy, RetTy, Ty, TypeProperties, ValueForm};
use crate::value_form::{classify_ty, validate_type_definitions};
use crate::{CheckUnit, TypeCheckOutput};
use faro_diag::{Diagnostic, JsonValue, Span};
use faro_syntax::ast::*;
use std::collections::{BTreeSet, HashMap};

pub fn check_files(units: &[CheckUnit<'_>]) -> TypeCheckOutput {
    let mut symbols = SymbolTable::with_prelude();
    let mut diagnostics = Vec::new();

    for unit in units {
        symbols.collect_file(unit.module_id, unit.file, &mut diagnostics);
    }
    let type_props = validate_type_definitions(&symbols, &mut diagnostics);

    let mut checker = TypeChecker {
        symbols,
        type_props,
        expr_types: HashMap::new(),
        diagnostics,
        scopes: Vec::new(),
        current_module: String::new(),
        current_ret: RetTy::unit(),
        current_type_params: Vec::new(),
        contract_mode: ContractMode::None,
    };

    for unit in units {
        checker.current_module = unit.module_id.to_string();
        checker.check_file(unit.file);
    }

    TypeCheckOutput {
        symbols: checker.symbols,
        type_props: checker.type_props,
        expr_types: checker.expr_types,
        diagnostics: checker.diagnostics,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ContractMode {
    None,
    Require,
    Ensure,
    Onfail,
    Invariant,
    Decreases,
}

impl ContractMode {
    fn is_contract(self) -> bool {
        self != ContractMode::None
    }
}

struct TypeChecker {
    symbols: SymbolTable,
    type_props: HashMap<String, TypeProperties>,
    expr_types: HashMap<(String, usize, usize), Ty>,
    diagnostics: Vec<Diagnostic>,
    scopes: Vec<HashMap<String, Ty>>,
    current_module: String,
    current_ret: RetTy,
    current_type_params: Vec<String>,
    contract_mode: ContractMode,
}

impl TypeChecker {
    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn define_local(&mut self, name: String, ty: Ty) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name, ty);
        }
    }

    fn lookup_local(&self, name: &str) -> Option<Ty> {
        for scope in self.scopes.iter().rev() {
            if let Some(ty) = scope.get(name) {
                return Some(ty.clone());
            }
        }
        None
    }

    fn record_expr_ty(&mut self, span: &Span, ty: Ty) -> Ty {
        self.expr_types
            .insert((span.file.clone(), span.start, span.end), ty.clone());
        ty
    }

    fn check_file(&mut self, file: &File) {
        for item in &file.items {
            self.check_item(item);
        }
    }

    fn check_item(&mut self, item: &Item) {
        match &item.kind {
            ItemKind::Fn(f) => {
                let finfo = self.symbols.fns.get(&f.sig.name).cloned();
                if let Some(info) = finfo {
                    self.check_fn_decl(f, &info);
                }
            }
            ItemKind::Struct(s) => {
                let sinfo = self.symbols.structs.get(&s.name).cloned();
                if let Some(info) = sinfo {
                    self.push_scope();
                    for f in &info.fields {
                        self.define_local(f.name.clone(), f.ty.clone());
                    }
                    let prev = self.contract_mode;
                    self.contract_mode = ContractMode::Invariant;
                    for m in &s.members {
                        if let StructMember::Invariant(expr, sp) = m {
                            let ty = self.check_expr(expr, Some(&Ty::Prim(PrimTy::Bool)));
                            if !ty.is_error() && ty != Ty::Prim(PrimTy::Bool) {
                                self.diagnostics.push(Diagnostic::error(
                                    "E_CONTRACT_NOT_BOOL",
                                    sp.clone(),
                                    format!("Struct `invariant` must have type `bool`, found `{}`.", ty.display()),
                                ));
                            }
                        }
                    }
                    self.contract_mode = prev;
                    self.pop_scope();
                }
            }
            ItemKind::Impl(imp) => {
                let impl_tps: Vec<String> = imp
                    .generics
                    .iter()
                    .filter_map(|g| match g {
                        GenericParam::Type { name, .. } => Some(name.clone()),
                        GenericParam::Cap { .. } => None,
                    })
                    .collect();
                let self_ty_ast = imp.for_type.as_ref().unwrap_or(&imp.target_or_trait);
                let mut tmp = Vec::new();
                let self_ty = self.symbols.resolve_type_expr(self_ty_ast, &impl_tps, &mut tmp);
                let recv_name = type_head_name(&self_ty);
                for m in &imp.methods {
                    let minfo = recv_name
                        .as_deref()
                        .and_then(|r| self.symbols.lookup_method(r, &m.func.sig.name))
                        .cloned();
                    if let Some(info) = minfo {
                        self.check_fn_decl(&m.func, &info);
                    }
                }
            }
            ItemKind::Const(c) => {
                let expected = self.symbols.consts.get(&c.name).map(|ci| ci.ty.clone());
                let ty = self.check_expr(&c.value, expected.as_ref());
                if let Some(exp) = expected {
                    self.expect_assignable(&ty, &exp, &c.value.span);
                }
            }
            ItemKind::Static(s) => {
                let expected = self.symbols.statics.get(&s.name).map(|si| si.ty.clone());
                let ty = self.check_expr(&s.value, expected.as_ref());
                if let Some(exp) = expected {
                    self.expect_assignable(&ty, &exp, &s.value.span);
                }
            }
            ItemKind::Comptime(block) => {
                self.push_scope();
                self.check_block(block, None);
                self.pop_scope();
            }
            ItemKind::Mod(m) => {
                if let Some(items) = &m.items {
                    let prev_mod = self.current_module.clone();
                    self.current_module = format!("{prev_mod}::{}", m.name);
                    for sub in items {
                        self.check_item(sub);
                    }
                    self.current_module = prev_mod;
                }
            }
            ItemKind::Enum(_)
            | ItemKind::Trait(_)
            | ItemKind::Cap(_)
            | ItemKind::TypeAlias(_)
            | ItemKind::Extern(_)
            | ItemKind::Use(_) => {}
        }
    }

    fn check_fn_decl(&mut self, f: &FnDecl, info: &FnInfo) {
        let prev_ret = self.current_ret.clone();
        let prev_tps = self.current_type_params.clone();
        self.current_ret = info.ret.clone();
        self.current_type_params = info.type_params.clone();

        self.push_scope();
        for p in &info.params {
            if let Some(ref name) = p.name {
                self.define_local(name.clone(), p.ty.clone());
            }
        }

        if let Some(contract) = &f.contract {
            self.check_contract(contract, info);
        }

        self.check_block(&f.body, Some(&info.ret.ty));

        self.pop_scope();
        self.current_ret = prev_ret;
        self.current_type_params = prev_tps;
    }

    fn check_contract(&mut self, contract: &Contract, info: &FnInfo) {
        for clause in &contract.clauses {
            let prev_mode = self.contract_mode;
            self.push_scope();
            let (expr, sp, mode) = match clause {
                ContractClause::Require(e, sp) => (e, sp, ContractMode::Require),
                ContractClause::Ensure(e, sp) => {
                    self.define_local("result".into(), info.ret.ty.clone());
                    (e, sp, ContractMode::Ensure)
                }
                ContractClause::Onfail(e, sp) => {
                    let err_ty = if info.ret.errors.len() == 1 {
                        let name = info.ret.errors.iter().next().unwrap().clone();
                        Ty::Named { name, args: vec![] }
                    } else if info.ret.errors.is_empty() {
                        Ty::Prim(PrimTy::Never)
                    } else {
                        Ty::Named {
                            name: info
                                .ret
                                .errors
                                .iter()
                                .cloned()
                                .collect::<Vec<_>>()
                                .join("|"),
                            args: vec![],
                        }
                    };
                    self.define_local("err".into(), err_ty);
                    (e, sp, ContractMode::Onfail)
                }
            };
            self.contract_mode = mode;
            let ty = self.check_expr(expr, Some(&Ty::Prim(PrimTy::Bool)));
            if !ty.is_error() && ty != Ty::Prim(PrimTy::Bool) {
                self.diagnostics.push(Diagnostic::error(
                    "E_CONTRACT_NOT_BOOL",
                    sp.clone(),
                    format!("Contract clause must have type `bool`, found `{}`.", ty.display()),
                ));
            }
            self.contract_mode = prev_mode;
            self.pop_scope();
        }
    }

    fn check_block(&mut self, block: &Block, expected_tail: Option<&Ty>) -> Ty {
        self.push_scope();
        let mut last_ty = Ty::Prim(PrimTy::Unit);
        let len = block.stmts.len();
        for (idx, stmt) in block.stmts.iter().enumerate() {
            let is_last = idx + 1 == len;
            last_ty = self.check_stmt(stmt, if is_last { expected_tail } else { None });
        }
        self.pop_scope();
        last_ty
    }

    fn check_stmt(&mut self, stmt: &Stmt, expected: Option<&Ty>) -> Ty {
        match &stmt.kind {
            StmtKind::Let {
                pattern,
                ty,
                value,
                ..
            } => {
                let mut resolve_diags = Vec::new();
                let annot = ty.as_ref().map(|t| {
                    self.symbols
                        .resolve_type_expr(t, &self.current_type_params, &mut resolve_diags)
                });
                self.diagnostics.extend(resolve_diags);
                let val_ty = self.check_expr(value, annot.as_ref());
                let bound_ty = if let Some(exp) = annot {
                    self.expect_assignable(&val_ty, &exp, &value.span);
                    exp
                } else {
                    self.default_literal_ty(&val_ty)
                };
                self.bind_pattern(pattern, &bound_ty);
                Ty::Prim(PrimTy::Unit)
            }
            StmtKind::Return(opt_expr) => {
                if self.contract_mode.is_contract() {
                    self.diagnostics.push(Diagnostic::error(
                        "E_CONTRACT_IMPURE",
                        stmt.span.clone(),
                        "`return` is not allowed inside a contract expression.",
                    ));
                }
                let expected_ret = self.current_ret.ty.clone();
                match opt_expr {
                    Some(e) => {
                        let got = self.check_expr(e, Some(&expected_ret));
                        self.expect_assignable(&got, &expected_ret, &e.span);
                    }
                    None => {
                        self.expect_assignable(
                            &Ty::Prim(PrimTy::Unit),
                            &expected_ret,
                            &stmt.span,
                        );
                    }
                }
                Ty::Prim(PrimTy::Never)
            }
            StmtKind::Fail(expr) => {
                if self.contract_mode.is_contract() {
                    self.diagnostics.push(Diagnostic::error(
                        "E_CONTRACT_IMPURE",
                        stmt.span.clone(),
                        "`fail` is not allowed inside a contract expression.",
                    ));
                }
                let err_ty = self.check_expr(expr, None);
                self.check_error_membership(&err_ty, &expr.span);
                Ty::Prim(PrimTy::Never)
            }
            StmtKind::Break | StmtKind::Continue => Ty::Prim(PrimTy::Never),
            StmtKind::While {
                cond,
                clauses,
                body,
            } => {
                let cty = self.check_expr(cond, Some(&Ty::Prim(PrimTy::Bool)));
                self.expect_assignable(&cty, &Ty::Prim(PrimTy::Bool), &cond.span);
                for clause in clauses {
                    let prev = self.contract_mode;
                    match clause {
                        LoopClause::Invariant(e, sp) => {
                            self.contract_mode = ContractMode::Invariant;
                            let ty = self.check_expr(e, Some(&Ty::Prim(PrimTy::Bool)));
                            if !ty.is_error() && ty != Ty::Prim(PrimTy::Bool) {
                                self.diagnostics.push(Diagnostic::error(
                                    "E_CONTRACT_NOT_BOOL",
                                    sp.clone(),
                                    format!("Loop `invariant` must have type `bool`, found `{}`.", ty.display()),
                                ));
                            }
                        }
                        LoopClause::Decreases(e, sp) => {
                            self.contract_mode = ContractMode::Decreases;
                            let ty = self.check_expr(e, None);
                            if !ty.is_error() && !ty.is_int_like() {
                                self.diagnostics.push(Diagnostic::error(
                                    "E_DECREASES_NOT_INT",
                                    sp.clone(),
                                    format!("Loop `decreases` metric must be an integer type, found `{}`.", ty.display()),
                                ));
                            }
                        }
                    }
                    self.contract_mode = prev;
                }
                self.check_block(body, None);
                Ty::Prim(PrimTy::Unit)
            }
            StmtKind::For {
                pattern,
                iter,
                body,
                ..
            } => {
                let iter_ty = self.check_expr(iter, None);
                let elem_ty = self.iterable_elem_ty(&iter_ty, &iter.span);
                self.push_scope();
                self.bind_pattern(pattern, &elem_ty);
                self.check_block(body, None);
                self.pop_scope();
                Ty::Prim(PrimTy::Unit)
            }
            StmtKind::With { bindings, body } => {
                for b in bindings {
                    self.check_expr(&b.value, None);
                }
                self.check_block(body, expected)
            }
            StmtKind::Assign { target, value } => {
                if self.contract_mode.is_contract() {
                    self.diagnostics.push(Diagnostic::error(
                        "E_CONTRACT_IMPURE",
                        stmt.span.clone(),
                        "State mutation is not allowed inside a contract expression.",
                    ));
                }
                let lhs_ty = self.check_expr(target, None);
                self.check_field_write_permission(target);
                let rhs_ty = self.check_expr(value, Some(&lhs_ty));
                self.expect_assignable(&rhs_ty, &lhs_ty, &value.span);
                Ty::Prim(PrimTy::Unit)
            }
            StmtKind::Expr(e) => self.check_expr(e, expected),
        }
    }

    fn check_field_write_permission(&mut self, target: &Expr) {
        if let ExprKind::Field { base, field } = &target.kind {
            if let Some(base_ty) = self
                .expr_types
                .get(&(base.span.file.clone(), base.span.start, base.span.end))
                .cloned()
            {
                let unwrapped = self.unwrap_ref_ty(&base_ty);
                if let Ty::Named { name, .. } = unwrapped {
                    if let Some(sinfo) = self.symbols.structs.get(&name) {
                        if sinfo.module_id != self.current_module
                            && sinfo.module_id != "<prelude>"
                        {
                            self.diagnostics.push(Diagnostic::error(
                                "E_PUB_FIELD_READONLY",
                                target.span.clone(),
                                format!(
                                    "Field `{name}.{field}` is read-only outside module `{}`; mutate via a method on `{name}`.",
                                    sinfo.module_id
                                ),
                            ));
                        }
                    }
                }
            }
        }
    }

    fn iterable_elem_ty(&mut self, iter_ty: &Ty, span: &Span) -> Ty {
        match iter_ty {
            Ty::Error => Ty::Error,
            Ty::Range(inner) => (**inner).clone(),
            Ty::Array(elem, _) => (**elem).clone(),
            Ty::Named { name, args }
                if matches!(name.as_str(), "Slice" | "MutSlice" | "Vec" | "StaticSlice") =>
            {
                args.first().cloned().unwrap_or(Ty::Error)
            }
            other => {
                self.diagnostics.push(Diagnostic::error(
                    "E_NOT_ITERABLE",
                    span.clone(),
                    format!("Type `{}` is not iterable in `for`.", other.display()),
                ));
                Ty::Error
            }
        }
    }

    fn bind_pattern(&mut self, pat: &Pattern, ty: &Ty) {
        match &pat.kind {
            PatternKind::Ident(name) => {
                if name != "_" && name != "None" {
                    check_reserved_shadow(
                        name,
                        &pat.span,
                        self.contract_mode.is_contract(),
                        &mut self.diagnostics,
                    );
                    self.define_local(name.clone(), ty.clone());
                }
            }
            PatternKind::Tuple(elems) => match elems.len() {
                0 => {}
                1 => self.bind_pattern(&elems[0], ty),
                _ => {
                    if let Ty::Tuple(tys) = ty {
                        for (p, t) in elems.iter().zip(tys.iter()) {
                            self.bind_pattern(p, t);
                        }
                    } else {
                        for p in elems {
                            self.bind_pattern(p, &Ty::Error);
                        }
                    }
                }
            },
            PatternKind::Call { path, args } => {
                if path.len() == 1 && path[0] == "Some" {
                    let inner = match ty {
                        Ty::Named { name, args: targs } if name == "Option" => {
                            targs.first().cloned().unwrap_or(Ty::Error)
                        }
                        _ => Ty::Error,
                    };
                    if let Some(p) = args.first() {
                        self.bind_pattern(p, &inner);
                    }
                } else if path.len() == 1 && path[0] == "Ok" {
                    if let Some(p) = args.first() {
                        self.bind_pattern(p, ty);
                    }
                } else if path.len() == 1 && path[0] == "Err" {
                    if let Some(p) = args.first() {
                        self.bind_pattern(p, ty);
                    }
                } else if path.len() == 2 {
                    let ename = &path[0];
                    let vname = &path[1];
                    let payload = self
                        .symbols
                        .enums
                        .get(ename)
                        .and_then(|e| e.variants.get(vname))
                        .cloned()
                        .unwrap_or_default();
                    for (p, pt) in args.iter().zip(payload.iter()) {
                        self.bind_pattern(p, pt);
                    }
                }
            }
            PatternKind::Path(_)
            | PatternKind::Int(_)
            | PatternKind::Float(_)
            | PatternKind::Str(_)
            | PatternKind::Char(_)
            | PatternKind::Bool(_)
            | PatternKind::Error => {}
        }
    }

    fn unwrap_ref_ty(&self, ty: &Ty) -> Ty {
        match ty {
            Ty::Named { name, args } if matches!(name.as_str(), "Ref" | "MutRef") => {
                args.first().cloned().unwrap_or(Ty::Error)
            }
            other => other.clone(),
        }
    }

    fn check_expr(&mut self, expr: &Expr, expected: Option<&Ty>) -> Ty {
        let ty = self.check_expr_inner(expr, expected);
        self.record_expr_ty(&expr.span, ty)
    }

    fn check_expr_inner(&mut self, expr: &Expr, expected: Option<&Ty>) -> Ty {
        match &expr.kind {
            ExprKind::Error => Ty::Error,
            ExprKind::Int(_) => match expected {
                Some(Ty::Prim(p)) if p.is_int() => Ty::Prim(*p),
                _ => Ty::IntVar,
            },
            ExprKind::Float(_) => match expected {
                Some(Ty::Prim(p)) if p.is_float() => Ty::Prim(*p),
                _ => Ty::FloatVar,
            },
            ExprKind::Str(_) => match expected {
                Some(Ty::Prim(PrimTy::String)) => Ty::Prim(PrimTy::String),
                Some(Ty::Prim(PrimTy::Str)) => Ty::Prim(PrimTy::Str),
                Some(Ty::Prim(PrimTy::StaticStr)) => Ty::Prim(PrimTy::StaticStr),
                _ => Ty::StrLit,
            },
            ExprKind::Char(_) => Ty::Prim(PrimTy::Char),
            ExprKind::Bool(_) => Ty::Prim(PrimTy::Bool),
            ExprKind::SelfRef => self.lookup_local("self").unwrap_or_else(|| {
                self.diagnostics.push(Diagnostic::error(
                    "E_UNRESOLVED_NAME",
                    expr.span.clone(),
                    "`self` is only valid inside methods.",
                ));
                Ty::Error
            }),
            ExprKind::Ident(name) => {
                if name == "<error>" {
                    return Ty::Error;
                }
                if name == "None" {
                    return match expected {
                        Some(Ty::Named { name: n, args }) if n == "Option" => Ty::Named {
                            name: "Option".into(),
                            args: args.clone(),
                        },
                        _ => Ty::Named {
                            name: "Option".into(),
                            args: vec![Ty::TypeParam("_".into())],
                        },
                    };
                }
                if let Some(ty) = self.lookup_local(name) {
                    return ty;
                }
                if let Some(c) = self.symbols.consts.get(name) {
                    return c.ty.clone();
                }
                if let Some(s) = self.symbols.statics.get(name) {
                    return s.ty.clone();
                }
                if let Some(f) = self.symbols.fns.get(name) {
                    return Ty::Fn {
                        params: f.params.iter().map(|p| (p.mode, p.ty.clone())).collect(),
                        ret: Box::new(f.ret.clone()),
                        uses: f.uses.clone(),
                    };
                }
                // Type/Cap/Enum/Module names are resolved in Field/Call contexts; if reached bare, check known namespaces
                if self.symbols.structs.contains_key(name)
                    || self.symbols.enums.contains_key(name)
                    || self.symbols.caps.contains_key(name)
                    || PrimTy::from_name(name).is_some()
                    || name == "ui"
                {
                    return Ty::Named {
                        name: name.clone(),
                        args: vec![],
                    };
                }
                self.diagnostics.push(Diagnostic::error(
                    "E_UNRESOLVED_NAME",
                    expr.span.clone(),
                    format!("Unresolved identifier `{name}`."),
                ));
                Ty::Error
            }
            ExprKind::Tuple(elems) => match elems.len() {
                0 => Ty::Prim(PrimTy::Unit),
                1 => self.check_expr(&elems[0], expected),
                _ => {
                    let exp_elems = match expected {
                        Some(Ty::Tuple(ts)) if ts.len() == elems.len() => Some(ts),
                        _ => None,
                    };
                    let tys = elems
                        .iter()
                        .enumerate()
                        .map(|(i, e)| {
                            let exp = exp_elems.and_then(|ts| ts.get(i));
                            self.check_expr(e, exp)
                        })
                        .collect();
                    Ty::Tuple(tys)
                }
            },
            ExprKind::Array(elems) => {
                let exp_elem = match expected {
                    Some(Ty::Array(et, _)) => Some((**et).clone()),
                    Some(Ty::Named { name, args })
                        if matches!(name.as_str(), "Slice" | "MutSlice" | "Vec" | "StaticSlice") =>
                    {
                        args.first().cloned()
                    }
                    _ => None,
                };
                let mut elem_ty = exp_elem.clone().unwrap_or(Ty::Error);
                for (i, e) in elems.iter().enumerate() {
                    let t = self.check_expr(e, if i == 0 { exp_elem.as_ref() } else { Some(&elem_ty) });
                    if i == 0 && exp_elem.is_none() {
                        elem_ty = self.default_literal_ty(&t);
                    } else if !elem_ty.is_error() {
                        self.expect_assignable(&t, &elem_ty, &e.span);
                    }
                }
                match expected {
                    Some(Ty::Named { name, .. }) if name == "Slice" => Ty::Named {
                        name: "Slice".into(),
                        args: vec![elem_ty],
                    },
                    Some(Ty::Named { name, .. }) if name == "Vec" => Ty::Named {
                        name: "Vec".into(),
                        args: vec![elem_ty],
                    },
                    _ => Ty::Array(Box::new(elem_ty), elems.len()),
                }
            }
            ExprKind::ArrayRepeat { elem, count } => {
                let exp_elem = match expected {
                    Some(Ty::Array(et, _)) => Some((**et).clone()),
                    _ => None,
                };
                let et = self.check_expr(elem, exp_elem.as_ref());
                let ct = self.check_expr(count, Some(&Ty::Prim(PrimTy::Usize)));
                self.expect_assignable(&ct, &Ty::Prim(PrimTy::Usize), &count.span);
                let n = match &count.kind {
                    ExprKind::Int(raw) => raw.replace('_', "").parse::<usize>().unwrap_or(0),
                    _ => 0,
                };
                Ty::Array(Box::new(self.default_literal_ty(&et)), n)
            }
            ExprKind::Unary { op, expr: inner } => match op {
                UnaryOp::Neg => {
                    let t = self.check_expr(inner, expected);
                    if !t.is_error() && !t.is_numeric_like() {
                        self.diagnostics.push(Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            expr.span.clone(),
                            format!("Unary `-` requires a numeric type, found `{}`.", t.display()),
                        ));
                        return Ty::Error;
                    }
                    t
                }
                UnaryOp::Not => {
                    let t = self.check_expr(inner, Some(&Ty::Prim(PrimTy::Bool)));
                    self.expect_assignable(&t, &Ty::Prim(PrimTy::Bool), &inner.span);
                    Ty::Prim(PrimTy::Bool)
                }
            },
            ExprKind::Binary { op, lhs, rhs } => self.check_binary(*op, lhs, rhs, expected, &expr.span),
            ExprKind::Field { base, field } => self.check_field(base, field, &expr.span),
            ExprKind::Await(inner) => self.check_expr(inner, expected),
            ExprKind::Try(inner) => self.check_try(inner, &expr.span),
            ExprKind::Index { base, index } => {
                let bty = self.check_expr(base, None);
                let ity = self.check_expr(index, Some(&Ty::Prim(PrimTy::Usize)));
                self.expect_assignable(&ity, &Ty::Prim(PrimTy::Usize), &index.span);
                let unwrapped = self.unwrap_ref_ty(&bty);
                match unwrapped {
                    Ty::Error => Ty::Error,
                    Ty::Array(elem, _) => (*elem).clone(),
                    Ty::Named { name, args }
                        if matches!(name.as_str(), "Slice" | "MutSlice" | "Vec" | "StaticSlice") =>
                    {
                        args.first().cloned().unwrap_or(Ty::Error)
                    }
                    other => {
                        self.diagnostics.push(Diagnostic::error(
                            "E_NOT_INDEXABLE",
                            expr.span.clone(),
                            format!("Type `{}` cannot be indexed.", other.display()),
                        ));
                        Ty::Error
                    }
                }
            }
            ExprKind::Call { callee, args } => self.check_call(callee, args, expected, &expr.span),
            ExprKind::Closure { params, body } => {
                let (exp_params, exp_ret) = match expected {
                    Some(Ty::Fn { params: ps, ret, .. }) => (Some(ps.clone()), Some(ret.ty.clone())),
                    _ => (None, None),
                };
                self.push_scope();
                let mut bound_params = Vec::new();
                for (i, cp) in params.iter().enumerate() {
                    let pty = exp_params
                        .as_ref()
                        .and_then(|ps| ps.get(i))
                        .map(|(_, t)| t.clone())
                        .unwrap_or(Ty::IntVar);
                    let mode = if cp.is_inout {
                        ParamMode::Inout
                    } else {
                        ParamMode::Borrow
                    };
                    self.define_local(cp.name.clone(), pty.clone());
                    bound_params.push((mode, pty));
                }
                let body_ty = self.check_expr(body, exp_ret.as_ref());
                self.pop_scope();
                Ty::Fn {
                    params: bound_params,
                    ret: Box::new(RetTy::pure(body_ty)),
                    uses: vec![],
                }
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                let cty = self.check_expr(cond, Some(&Ty::Prim(PrimTy::Bool)));
                self.expect_assignable(&cty, &Ty::Prim(PrimTy::Bool), &cond.span);
                let then_ty = self.check_block(then_block, expected);
                if let Some(eb) = else_branch {
                    let else_ty = self.check_expr(eb, expected.or(Some(&then_ty)));
                    if then_ty.is_never() {
                        else_ty
                    } else if else_ty.is_never() {
                        then_ty
                    } else {
                        self.expect_assignable(&else_ty, &then_ty, &eb.span);
                        then_ty
                    }
                } else {
                    Ty::Prim(PrimTy::Unit)
                }
            }
            ExprKind::Match { scrutinee, arms } => self.check_match(scrutinee, arms, expected, &expr.span),
            ExprKind::Unsafe(b) | ExprKind::Comptime(b) | ExprKind::Block(b) => {
                self.check_block(b, expected)
            }
        }
    }

    fn check_binary(
        &mut self,
        op: BinaryOp,
        lhs: &Expr,
        rhs: &Expr,
        expected: Option<&Ty>,
        span: &Span,
    ) -> Ty {
        use BinaryOp::*;
        match op {
            And | Or => {
                let lt = self.check_expr(lhs, Some(&Ty::Prim(PrimTy::Bool)));
                let rt = self.check_expr(rhs, Some(&Ty::Prim(PrimTy::Bool)));
                self.expect_assignable(&lt, &Ty::Prim(PrimTy::Bool), &lhs.span);
                self.expect_assignable(&rt, &Ty::Prim(PrimTy::Bool), &rhs.span);
                Ty::Prim(PrimTy::Bool)
            }
            Add | Sub | Mul | Div | Rem => {
                let lt = self.check_expr(lhs, expected);
                let rt = self.check_expr(rhs, Some(&lt));
                if lt.is_error() || rt.is_error() {
                    return Ty::Error;
                }
                if !lt.is_numeric_like() || !rt.is_numeric_like() {
                    let hint = if op == Add
                        && matches!(
                            lt,
                            Ty::Prim(PrimTy::String | PrimTy::Str | PrimTy::StaticStr) | Ty::StrLit
                        ) {
                        "; Faro forbids operator overloading — use `String.fmt(...)` or `String.concat(...)`"
                    } else {
                        "; arithmetic operators only apply to numeric types"
                    };
                    self.diagnostics.push(Diagnostic::error(
                        "E_NO_OP_OVERLOAD",
                        span.clone(),
                        format!(
                            "Operator `{op:?}` is not supported for `{}` and `{}`{hint}.",
                            lt.display(),
                            rt.display()
                        ),
                    ));
                    return Ty::Error;
                }
                self.unify_numeric(&lt, &rt, span)
            }
            BitOr | BitXor | BitAnd | Shl | Shr => {
                let lt = self.check_expr(lhs, expected);
                let rt = self.check_expr(rhs, Some(&lt));
                if lt.is_error() || rt.is_error() {
                    return Ty::Error;
                }
                if !lt.is_int_like() || !rt.is_int_like() {
                    self.diagnostics.push(Diagnostic::error(
                        "E_NO_OP_OVERLOAD",
                        span.clone(),
                        format!(
                            "Bitwise operator requires integer types, found `{}` and `{}`.",
                            lt.display(),
                            rt.display()
                        ),
                    ));
                    return Ty::Error;
                }
                self.unify_numeric(&lt, &rt, span)
            }
            Lt | Le | Gt | Ge => {
                let lt = self.check_expr(lhs, None);
                let rt = self.check_expr(rhs, Some(&lt));
                if !lt.is_error() && !rt.is_error() {
                    if !lt.is_numeric_like() || !rt.is_numeric_like() {
                        self.diagnostics.push(Diagnostic::error(
                            "E_NO_OP_OVERLOAD",
                            span.clone(),
                            format!(
                                "Ordering operator requires numeric types (found `{}` and `{}`); use `.cmp()` for other types.",
                                lt.display(),
                                rt.display()
                            ),
                        ));
                    } else {
                        self.unify_numeric(&lt, &rt, span);
                    }
                }
                Ty::Prim(PrimTy::Bool)
            }
            Eq | Ne => {
                let lt = self.check_expr(lhs, None);
                let rt = self.check_expr(rhs, Some(&lt));
                if !lt.is_error() && !rt.is_error() {
                    let lprops = classify_ty(&lt, &self.symbols);
                    let rprops = classify_ty(&rt, &self.symbols);
                    if !lprops.structural_eq || !rprops.structural_eq {
                        self.diagnostics.push(Diagnostic::error(
                            "E_NO_STRUCTURAL_EQ",
                            span.clone(),
                            format!(
                                "Structural `==`/`!=` is not defined for `{}` and `{}` (forbidden on floats, `unique`, mutable views, and closures).",
                                lt.display(),
                                rt.display()
                            ),
                        ));
                    } else {
                        self.expect_assignable(&rt, &lt, span);
                    }
                }
                Ty::Prim(PrimTy::Bool)
            }
            Range => {
                let lt = self.check_expr(lhs, None);
                let rt = self.check_expr(rhs, Some(&lt));
                if lt.is_error() || rt.is_error() {
                    return Ty::Error;
                }
                if !lt.is_int_like() || !rt.is_int_like() {
                    self.diagnostics.push(Diagnostic::error(
                        "E_TYPE_MISMATCH",
                        span.clone(),
                        format!(
                            "Range `..` requires integer endpoints, found `{}` and `{}`.",
                            lt.display(),
                            rt.display()
                        ),
                    ));
                    return Ty::Error;
                }
                let inner = self.unify_numeric(&lt, &rt, span);
                Ty::Range(Box::new(self.default_literal_ty(&inner)))
            }
        }
    }

    fn unify_numeric(&mut self, a: &Ty, b: &Ty, span: &Span) -> Ty {
        match (a, b) {
            (Ty::IntVar, Ty::Prim(p)) | (Ty::Prim(p), Ty::IntVar) if p.is_int() => Ty::Prim(*p),
            (Ty::FloatVar, Ty::Prim(p)) | (Ty::Prim(p), Ty::FloatVar) if p.is_float() => {
                Ty::Prim(*p)
            }
            (Ty::IntVar, Ty::IntVar) => Ty::IntVar,
            (Ty::FloatVar, Ty::FloatVar) => Ty::FloatVar,
            (x, y) if x == y => x.clone(),
            _ => {
                self.diagnostics.push(Diagnostic::error(
                    "E_TYPE_MISMATCH",
                    span.clone(),
                    format!(
                        "Mismatched numeric types `{}` and `{}`; implicit numeric conversion is forbidden.",
                        a.display(),
                        b.display()
                    ),
                ));
                Ty::Error
            }
        }
    }

    fn check_field(&mut self, base: &Expr, field: &str, span: &Span) -> Ty {
        // Enum variant value: `EnumName.Variant`
        if let ExprKind::Ident(ename) = &base.kind {
            if self.lookup_local(ename).is_none() {
                if let Some(einfo) = self.symbols.enums.get(ename) {
                    if einfo.variants.contains_key(field) {
                        return Ty::Named {
                            name: ename.clone(),
                            args: vec![],
                        };
                    }
                    self.diagnostics.push(Diagnostic::error(
                        "E_UNKNOWN_VARIANT",
                        span.clone(),
                        format!("Enum `{ename}` has no variant `{field}`."),
                    ));
                    return Ty::Error;
                }
            }
        }

        let base_ty = self.check_expr(base, None);
        if base_ty.is_error() {
            return Ty::Error;
        }

        // Mmio<T> register field access (§8.3): T must be @repr(C) and field must be Volatile<U>
        if let Ty::Named { name, args } = &base_ty {
            if name == "Mmio" {
                if let Some(Ty::Named { name: reg_name, .. }) = args.first() {
                    if let Some(sinfo) = self.symbols.structs.get(reg_name) {
                        if !sinfo.is_repr_c {
                            self.diagnostics.push(Diagnostic::error(
                                "E_MMIO_NOT_REPR_C",
                                span.clone(),
                                format!("`Mmio<{reg_name}>` requires `@repr(C)` on `{reg_name}`."),
                            ));
                        }
                        if let Some(finfo) = sinfo.fields.iter().find(|f| f.name == field) {
                            let is_volatile = matches!(&finfo.ty, Ty::Named { name: fnm, .. } if fnm == "Volatile");
                            if !is_volatile {
                                self.diagnostics.push(Diagnostic::error(
                                    "E_MMIO_NON_VOLATILE",
                                    span.clone(),
                                    format!(
                                        "Non-`Volatile` field `{reg_name}.{field}` is reserved padding and cannot be accessed through `Mmio<{reg_name}>`."
                                    ),
                                ));
                                return Ty::Error;
                            }
                            return finfo.ty.clone();
                        }
                    }
                }
                self.diagnostics.push(Diagnostic::error(
                    "E_UNKNOWN_FIELD",
                    span.clone(),
                    format!("Unknown MMIO register field `{field}` on `{}`.", base_ty.display()),
                ));
                return Ty::Error;
            }
        }

        // Transparent field projection through `Ref<T>` / `MutRef<T>`
        let unwrapped = self.unwrap_ref_ty(&base_ty);
        if let Ty::Named { name, args } = &unwrapped {
            if let Some(sinfo) = self.symbols.structs.get(name) {
                if let Some(finfo) = sinfo.fields.iter().find(|f| f.name == field) {
                    if !finfo.is_pub && sinfo.module_id != self.current_module {
                        self.diagnostics.push(Diagnostic::error(
                            "E_PRIVATE_FIELD",
                            span.clone(),
                            format!("Field `{name}.{field}` is private."),
                        ));
                    }
                    let mut map = HashMap::new();
                    for (tp, arg) in sinfo.type_params.iter().zip(args.iter()) {
                        map.insert(tp.clone(), arg.clone());
                    }
                    return finfo.ty.subst(&map);
                }
            }
        }

        self.diagnostics.push(Diagnostic::error(
            "E_UNKNOWN_FIELD",
            span.clone(),
            format!("Type `{}` has no field `{field}`.", base_ty.display()),
        ));
        Ty::Error
    }

    fn check_call(
        &mut self,
        callee: &Expr,
        args: &[CallArg],
        expected: Option<&Ty>,
        span: &Span,
    ) -> Ty {
        // 1. Contract & comptime predeclared call forms: `old(e)`, `forall(r, |i| p)`, `exists`, `size_of(T)`, `align_of(T)`, `Some(v)`, `Ok(v)`, `Err(e)`
        if let ExprKind::Ident(name) = &callee.kind {
            if self.lookup_local(name).is_none() {
                match name.as_str() {
                    "old" => {
                        if !matches!(self.contract_mode, ContractMode::Ensure | ContractMode::Onfail)
                        {
                            self.diagnostics.push(Diagnostic::error(
                                "E_OLD_OUTSIDE_POSTCONDITION",
                                span.clone(),
                                "`old(...)` is only allowed inside `ensure` and `onfail` clauses.",
                            ));
                        }
                        return args
                            .first()
                            .map(|a| self.check_expr(&a.value, expected))
                            .unwrap_or(Ty::Error);
                    }
                    "forall" | "exists" => {
                        if !self.contract_mode.is_contract() {
                            self.diagnostics.push(Diagnostic::error(
                                "E_QUANTIFIER_OUTSIDE_CONTRACT",
                                span.clone(),
                                format!("`{name}(...)` is only allowed inside contract/invariant expressions."),
                            ));
                        }
                        if args.len() == 2 {
                            let rty = self.check_expr(&args[0].value, None);
                            let idx_ty = match rty {
                                Ty::Range(inner) => *inner,
                                _ => Ty::Prim(PrimTy::Usize),
                            };
                            let pred_exp = Ty::Fn {
                                params: vec![(ParamMode::Borrow, idx_ty)],
                                ret: Box::new(RetTy::pure(Ty::Prim(PrimTy::Bool))),
                                uses: vec![],
                            };
                            let pty = self.check_expr(&args[1].value, Some(&pred_exp));
                            if let Ty::Fn { ret, .. } = pty {
                                self.expect_assignable(&ret.ty, &Ty::Prim(PrimTy::Bool), &args[1].span);
                            }
                        }
                        return Ty::Prim(PrimTy::Bool);
                    }
                    "size_of" | "align_of" => return Ty::Prim(PrimTy::Usize),
                    "Some" => {
                        let exp_inner = match expected {
                            Some(Ty::Named { name: n, args: a }) if n == "Option" => a.first(),
                            _ => None,
                        };
                        let inner = args
                            .first()
                            .map(|a| self.check_expr(&a.value, exp_inner))
                            .unwrap_or(Ty::Error);
                        return Ty::Named {
                            name: "Option".into(),
                            args: vec![self.default_literal_ty(&inner)],
                        };
                    }
                    "Ok" => {
                        return args
                            .first()
                            .map(|a| self.check_expr(&a.value, expected))
                            .unwrap_or(Ty::Error);
                    }
                    "Err" => {
                        return args
                            .first()
                            .map(|a| self.check_expr(&a.value, None))
                            .unwrap_or(Ty::Error);
                    }
                    _ => {}
                }

                // Struct positional/named constructor: `Account(id: 1, balance: 0)`
                if let Some(sinfo) = self.symbols.structs.get(name).cloned() {
                    return self.check_struct_ctor(&sinfo, args, expected, span);
                }

                // Top-level function call
                if let Some(finfo) = self.symbols.fns.get(name).cloned() {
                    return self.check_fn_call(&finfo, None, args, expected, span);
                }
            }
        }

        // 2. Method / Associated function / Capability op / Module fn: `Base.member(args)`
        if let ExprKind::Field { base, field } = &callee.kind {
            if let ExprKind::Ident(head) = &base.kind {
                if self.lookup_local(head).is_none() {
                    // Module function: `ui.vstack(...)`
                    if let Some(finfo) = self
                        .symbols
                        .mod_fns
                        .get(&(head.clone(), field.clone()))
                        .cloned()
                    {
                        return self.check_fn_call(&finfo, None, args, expected, span);
                    }
                    // Capability op: `Clock.now()`, `Ui.read(count)`, `Hardware.map(...)`
                    if let Some(op_info) = self.symbols.lookup_cap_op(head, field).cloned() {
                        return self.check_fn_call(&op_info, None, args, expected, span);
                    }
                    // Enum tuple variant constructor: `Tree.Leaf(x)`
                    if let Some(einfo) = self.symbols.enums.get(head).cloned() {
                        if let Some(payload) = einfo.variants.get(field) {
                            let mut map = HashMap::new();
                            if let Some(Ty::Named { name: en, args: eargs }) = expected {
                                if en == head {
                                    for (tp, ea) in einfo.type_params.iter().zip(eargs.iter()) {
                                        map.insert(tp.clone(), ea.clone());
                                    }
                                }
                            }
                            for (arg, pty) in args.iter().zip(payload.iter()) {
                                let exp_t = pty.subst(&map);
                                let got = self.check_expr(&arg.value, Some(&exp_t));
                                self.unify_type_params(&exp_t, &got, &mut map);
                            }
                            let resolved_args = einfo
                                .type_params
                                .iter()
                                .map(|tp| map.get(tp).cloned().unwrap_or(Ty::Error))
                                .collect();
                            return Ty::Named {
                                name: head.clone(),
                                args: resolved_args,
                            };
                        }
                    }
                    // Associated method on type: `Vec.new()`, `Lexer.new(input)`, `u64.from_u32(x)`
                    if let Some(minfo) = self.symbols.lookup_method(head, field).cloned() {
                        return self.check_fn_call(&minfo, None, args, expected, span);
                    }
                }
            }

            // Instance method call: `recv.method(args)` (with transparent `Ref`/`MutRef` projection)
            let recv_ty = self.check_expr(base, None);
            if recv_ty.is_error() {
                return Ty::Error;
            }
            let unwrapped = self.unwrap_ref_ty(&recv_ty);
            let recv_head = match &unwrapped {
                Ty::Prim(PrimTy::StaticStr) | Ty::StrLit => Some("str".to_string()),
                other => type_head_name(other),
            };
            if let Some(rname) = recv_head {
                if let Some(minfo) = self.symbols.lookup_method(&rname, field).cloned() {
                    return self.check_fn_call(&minfo, Some(&unwrapped), args, expected, span);
                }
            }
            self.diagnostics.push(Diagnostic::error(
                "E_UNKNOWN_METHOD",
                span.clone(),
                format!("Type `{}` has no method `{field}`.", recv_ty.display()),
            ));
            return Ty::Error;
        }

        // 3. Indirect closure / function-value call: `f(args)`
        let callee_ty = self.check_expr(callee, None);
        if callee_ty.is_error() {
            return Ty::Error;
        }
        if let Ty::Fn { params, ret, uses } = callee_ty {
            if self.contract_mode.is_contract() && !uses.is_empty() {
                self.diagnostics.push(Diagnostic::error(
                    "E_CONTRACT_IMPURE",
                    span.clone(),
                    "Impure function call (non-empty `uses`) is not allowed inside a contract.",
                ));
            }
            if args.len() != params.len() {
                self.diagnostics.push(Diagnostic::error(
                    "E_ARITY_MISMATCH",
                    span.clone(),
                    format!("Expected {} argument(s), found {}.", params.len(), args.len()),
                ));
            }
            for (arg, (mode, pty)) in args.iter().zip(params.iter()) {
                if self.contract_mode.is_contract() && *mode == ParamMode::Inout {
                    self.diagnostics.push(Diagnostic::error(
                        "E_CONTRACT_IMPURE",
                        arg.span.clone(),
                        "`inout` mutation is not allowed inside a contract expression.",
                    ));
                }
                let got = self.check_expr(&arg.value, Some(pty));
                self.expect_assignable(&got, pty, &arg.span);
            }
            return ret.ty;
        }

        self.diagnostics.push(Diagnostic::error(
            "E_NOT_CALLABLE",
            span.clone(),
            format!("Expression of type `{}` is not callable.", callee_ty.display()),
        ));
        Ty::Error
    }

    fn check_struct_ctor(
        &mut self,
        sinfo: &crate::symbols::StructInfo,
        args: &[CallArg],
        expected: Option<&Ty>,
        span: &Span,
    ) -> Ty {
        if sinfo.module_id != self.current_module && sinfo.module_id != "<prelude>" {
            if let Some(priv_f) = sinfo.fields.iter().find(|f| !f.is_pub) {
                self.diagnostics.push(Diagnostic::error(
                    "E_STRUCT_PRIVATE_FIELD",
                    span.clone(),
                    format!(
                        "Cannot construct `{}` outside module `{}` because field `{}` is private.",
                        sinfo.name, sinfo.module_id, priv_f.name
                    ),
                ));
            }
        }
        let mut subst = HashMap::new();
        if let Some(Ty::Named { name, args: eargs }) = expected {
            if name == &sinfo.name {
                for (tp, ea) in sinfo.type_params.iter().zip(eargs.iter()) {
                    subst.insert(tp.clone(), ea.clone());
                }
            }
        }
        if args.len() != sinfo.fields.len() {
            self.diagnostics.push(Diagnostic::error(
                "E_ARITY_MISMATCH",
                span.clone(),
                format!(
                    "Struct `{}` expects {} field(s), found {}.",
                    sinfo.name,
                    sinfo.fields.len(),
                    args.len()
                ),
            ));
        }
        for (i, arg) in args.iter().enumerate() {
            let field = if let Some(ref fname) = arg.name {
                sinfo.fields.iter().find(|f| &f.name == fname)
            } else {
                sinfo.fields.get(i)
            };
            if let Some(finfo) = field {
                let exp_ty = finfo.ty.subst(&subst);
                let got = self.check_expr(&arg.value, Some(&exp_ty));
                self.unify_type_params(&exp_ty, &got, &mut subst);
                let final_exp = finfo.ty.subst(&subst);
                self.expect_assignable(&got, &final_exp, &arg.span);
            } else if let Some(ref fname) = arg.name {
                self.diagnostics.push(Diagnostic::error(
                    "E_UNKNOWN_FIELD",
                    arg.span.clone(),
                    format!("Struct `{}` has no field `{fname}`.", sinfo.name),
                ));
            }
        }
        let type_args = sinfo
            .type_params
            .iter()
            .map(|tp| subst.get(tp).cloned().unwrap_or(Ty::Error))
            .collect();
        Ty::Named {
            name: sinfo.name.clone(),
            args: type_args,
        }
    }

    fn check_fn_call(
        &mut self,
        finfo: &FnInfo,
        recv_ty: Option<&Ty>,
        args: &[CallArg],
        expected: Option<&Ty>,
        span: &Span,
    ) -> Ty {
        if self.contract_mode.is_contract() && !finfo.uses.is_empty() {
            self.diagnostics.push(Diagnostic::error(
                "E_CONTRACT_IMPURE",
                span.clone(),
                format!(
                    "Cannot call impure function `{}` (declares `uses [{}]`) inside a contract.",
                    finfo.name,
                    finfo.uses.join(", ")
                ),
            ));
        }

        let mut subst = HashMap::new();
        // Seed type params from receiver type (e.g. `Vec<u64>.push(...)` -> T = u64)
        if let Some(rty) = recv_ty {
            if let Some(first_param) = finfo.params.first() {
                if first_param.is_self {
                    self.unify_type_params(&first_param.ty, rty, &mut subst);
                }
            }
        }
        // Seed type params from expected return type (e.g. `let v: Vec<u8> = Vec.new()`)
        if let Some(exp) = expected {
            self.unify_type_params(&finfo.ret.ty, exp, &mut subst);
        }

        let non_self_params: Vec<&crate::symbols::ParamInfo> =
            finfo.params.iter().filter(|p| !p.is_self).collect();

        if args.len() != non_self_params.len() {
            self.diagnostics.push(Diagnostic::error(
                "E_ARITY_MISMATCH",
                span.clone(),
                format!(
                    "Function `{}` expects {} argument(s), found {}.",
                    finfo.name,
                    non_self_params.len(),
                    args.len()
                ),
            ));
        }

        for (i, arg) in args.iter().enumerate() {
            let param = if let Some(ref aname) = arg.name {
                non_self_params
                    .iter()
                    .find(|p| p.name.as_deref() == Some(aname.as_str()))
                    .copied()
            } else {
                non_self_params.get(i).copied()
            };
            let Some(pinfo) = param else {
                if let Some(ref aname) = arg.name {
                    self.diagnostics.push(Diagnostic::error(
                        "E_UNKNOWN_ARG",
                        arg.span.clone(),
                        format!("Function `{}` has no parameter `{aname}`.", finfo.name),
                    ));
                }
                continue;
            };
            if self.contract_mode.is_contract() && pinfo.mode == ParamMode::Inout {
                self.diagnostics.push(Diagnostic::error(
                    "E_CONTRACT_IMPURE",
                    arg.span.clone(),
                    format!("`inout` parameter in call to `{}` is not allowed in contracts.", finfo.name),
                ));
            }
            let exp_ty = pinfo.ty.subst(&subst);
            let has_unresolved_tp = contains_type_param(&exp_ty);
            let got = self.check_expr(
                &arg.value,
                if has_unresolved_tp { None } else { Some(&exp_ty) },
            );
            self.unify_type_params(&exp_ty, &got, &mut subst);
            let final_exp = pinfo.ty.subst(&subst);
            if !contains_type_param(&final_exp) {
                self.expect_assignable(&got, &final_exp, &arg.span);
            }
        }

        // Return type carries error set metadata via `check_try` / `check_match`
        finfo.ret.ty.subst(&subst)
    }

    fn callee_error_set(&self, expr: &Expr) -> Option<BTreeSet<String>> {
        match &expr.kind {
            ExprKind::Await(inner) => self.callee_error_set(inner),
            ExprKind::Call { callee, .. } => match &callee.kind {
                ExprKind::Ident(name) => self.symbols.fns.get(name).map(|f| f.ret.errors.clone()),
                ExprKind::Field { base, field } => {
                    if let ExprKind::Ident(head) = &base.kind {
                        if let Some(op) = self.symbols.lookup_cap_op(head, field) {
                            return Some(op.ret.errors.clone());
                        }
                        if let Some(m) = self.symbols.lookup_method(head, field) {
                            return Some(m.ret.errors.clone());
                        }
                    }
                    let base_ty = self
                        .expr_types
                        .get(&(base.span.file.clone(), base.span.start, base.span.end))?;
                    let rname = type_head_name(&self.unwrap_ref_ty(base_ty))?;
                    self.symbols
                        .lookup_method(&rname, field)
                        .map(|m| m.ret.errors.clone())
                }
                _ => None,
            },
            _ => None,
        }
    }

    fn check_try(&mut self, inner: &Expr, span: &Span) -> Ty {
        if self.contract_mode.is_contract() {
            self.diagnostics.push(Diagnostic::error(
                "E_CONTRACT_IMPURE",
                span.clone(),
                "`?` error propagation is not allowed inside a contract expression.",
            ));
        }
        let ok_ty = self.check_expr(inner, None);
        let Some(callee_errs) = self.callee_error_set(inner) else {
            return ok_ty;
        };
        if callee_errs.is_empty() {
            self.diagnostics.push(Diagnostic::error(
                "E_TRY_ON_INFALLIBLE",
                span.clone(),
                "`?` applied to an infallible expression.",
            ));
            return ok_ty;
        }
        let missing: Vec<String> = callee_errs
            .difference(&self.current_ret.errors)
            .cloned()
            .collect();
        if !missing.is_empty() {
            self.diagnostics.push(
                Diagnostic::error(
                    "E_ERROR_NOT_SUBSET",
                    span.clone(),
                    format!(
                        "`?` cannot propagate error type(s) `{}`: caller's error set does not include them.",
                        missing.join(" | ")
                    ),
                )
                .with_context(
                    "missing_errors",
                    JsonValue::List(missing.into_iter().map(JsonValue::Str).collect()),
                ),
            );
        }
        ok_ty
    }

    fn check_error_membership(&mut self, err_ty: &Ty, span: &Span) {
        if err_ty.is_error() {
            return;
        }
        let Ty::Named { name, .. } = err_ty else {
            self.diagnostics.push(Diagnostic::error(
                "E_UNDECLARED_ERROR",
                span.clone(),
                format!("`fail` value `{}` is not a declared error enum.", err_ty.display()),
            ));
            return;
        };
        if !self.current_ret.errors.contains(name) {
            self.diagnostics.push(Diagnostic::error(
                "E_UNDECLARED_ERROR",
                span.clone(),
                format!(
                    "Error type `{name}` is not in enclosing function's error set."
                ),
            ));
        }
    }

    fn check_match(
        &mut self,
        scrutinee: &Expr,
        arms: &[MatchArm],
        expected: Option<&Ty>,
        span: &Span,
    ) -> Ty {
        let scrut_ty = self.check_expr(scrutinee, None);
        let scrut_errs = self.callee_error_set(scrutinee).unwrap_or_default();

        let mut result_ty: Option<Ty> = expected.cloned();
        let mut saw_wildcard = false;
        let mut saw_some = false;
        let mut saw_none = false;
        let mut saw_ok = false;
        let mut saw_err_catchall = false;
        let mut covered_variants: BTreeSet<String> = BTreeSet::new();

        for arm in arms {
            self.push_scope();
            match &arm.pattern.kind {
                PatternKind::Ident(name) if name == "_" => {
                    saw_wildcard = true;
                }
                PatternKind::Ident(name) if name == "None" => {
                    saw_none = true;
                }
                PatternKind::Ident(name) => {
                    saw_wildcard = true;
                    self.bind_pattern(&arm.pattern, &scrut_ty);
                }
                PatternKind::Call { path, args } if path.len() == 1 && path[0] == "Some" => {
                    saw_some = true;
                    self.bind_pattern(&arm.pattern, &scrut_ty);
                }
                PatternKind::Call { path, args } if path.len() == 1 && path[0] == "Ok" => {
                    saw_ok = true;
                    if let Some(p) = args.first() {
                        self.bind_pattern(p, &scrut_ty);
                    }
                }
                PatternKind::Call { path, args } if path.len() == 1 && path[0] == "Err" => {
                    if let Some(p) = args.first() {
                        match &p.kind {
                            PatternKind::Ident(_) => {
                                saw_err_catchall = true;
                                let err_ty = if scrut_errs.len() == 1 {
                                    Ty::Named {
                                        name: scrut_errs.iter().next().unwrap().clone(),
                                        args: vec![],
                                    }
                                } else {
                                    Ty::Error
                                };
                                self.bind_pattern(p, &err_ty);
                            }
                            PatternKind::Path(segs) if segs.len() == 2 => {
                                covered_variants.insert(format!("{}.{}", segs[0], segs[1]));
                            }
                            _ => {}
                        }
                    }
                }
                PatternKind::Path(segs) if segs.len() == 2 => {
                    covered_variants.insert(segs[1].clone());
                }
                PatternKind::Call { path, .. } if path.len() == 2 => {
                    covered_variants.insert(path[1].clone());
                    self.bind_pattern(&arm.pattern, &scrut_ty);
                }
                _ => {
                    self.bind_pattern(&arm.pattern, &scrut_ty);
                }
            }

            let arm_ty = match &arm.body {
                ArmBody::Expr(e) => self.check_expr(e, result_ty.as_ref()),
                ArmBody::Fail(e) => {
                    let et = self.check_expr(e, None);
                    self.check_error_membership(&et, &e.span);
                    Ty::Prim(PrimTy::Never)
                }
                ArmBody::Return(opt) => {
                    let ret_t = self.current_ret.ty.clone();
                    if let Some(e) = opt {
                        let got = self.check_expr(e, Some(&ret_t));
                        self.expect_assignable(&got, &ret_t, &e.span);
                    }
                    Ty::Prim(PrimTy::Never)
                }
                ArmBody::Break | ArmBody::Continue => Ty::Prim(PrimTy::Never),
            };
            self.pop_scope();

            if !arm_ty.is_never() && !arm_ty.is_error() {
                if let Some(ref prev) = result_ty {
                    self.expect_assignable(&arm_ty, prev, &arm.span);
                } else {
                    result_ty = Some(arm_ty);
                }
            }
        }

        // Exhaustiveness checking (§6.1)
        if !saw_wildcard {
            if !scrut_errs.is_empty() {
                if !saw_ok || !saw_err_catchall {
                    let mut missing_err_variants = Vec::new();
                    for ename in &scrut_errs {
                        if let Some(einfo) = self.symbols.enums.get(ename) {
                            for v in einfo.variants.keys() {
                                let key = format!("{ename}.{v}");
                                if !covered_variants.contains(&key) {
                                    missing_err_variants.push(key);
                                }
                            }
                        }
                    }
                    if !saw_ok || (!saw_err_catchall && !missing_err_variants.is_empty()) {
                        self.diagnostics.push(Diagnostic::error(
                            "E_MATCH_NON_EXHAUSTIVE",
                            span.clone(),
                            "Non-exhaustive `match` on fallible expression: handle `Ok(...)` and all error variants.",
                        ));
                    }
                }
            } else if let Ty::Named { name, .. } = &scrut_ty {
                if name == "Option" {
                    if !(saw_some && saw_none) {
                        self.diagnostics.push(Diagnostic::error(
                            "E_MATCH_NON_EXHAUSTIVE",
                            span.clone(),
                            "Non-exhaustive `match` on `Option`: must cover both `Some(...)` and `None`.",
                        ));
                    }
                } else if let Some(einfo) = self.symbols.enums.get(name) {
                    let missing: Vec<&String> = einfo
                        .variants
                        .keys()
                        .filter(|v| !covered_variants.contains(*v))
                        .collect();
                    if !missing.is_empty() {
                        self.diagnostics.push(Diagnostic::error(
                            "E_MATCH_NON_EXHAUSTIVE",
                            span.clone(),
                            format!(
                                "Non-exhaustive `match` on enum `{name}`; missing variant(s): {}.",
                                missing
                                    .iter()
                                    .map(|s| s.as_str())
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ),
                        ));
                    }
                }
            }
        }

        result_ty.unwrap_or(Ty::Prim(PrimTy::Unit))
    }

    fn unify_type_params(&self, pattern: &Ty, actual: &Ty, map: &mut HashMap<String, Ty>) {
        if actual.is_error() {
            return;
        }
        match (pattern, actual) {
            (Ty::TypeParam(tp), act) => {
                let resolved = self.default_literal_ty(act);
                map.entry(tp.clone()).or_insert(resolved);
            }
            (
                Ty::Named { name: n1, args: a1 },
                Ty::Named { name: n2, args: a2 },
            ) if n1 == n2 && a1.len() == a2.len() => {
                for (p, a) in a1.iter().zip(a2.iter()) {
                    self.unify_type_params(p, a, map);
                }
            }
            (Ty::Tuple(t1), Ty::Tuple(t2)) if t1.len() == t2.len() => {
                for (p, a) in t1.iter().zip(t2.iter()) {
                    self.unify_type_params(p, a, map);
                }
            }
            (Ty::Array(e1, _), Ty::Array(e2, _)) => self.unify_type_params(e1, e2, map),
            (
                Ty::Fn { params: p1, ret: r1, .. },
                Ty::Fn { params: p2, ret: r2, .. },
            ) if p1.len() == p2.len() => {
                for ((_, t1), (_, t2)) in p1.iter().zip(p2.iter()) {
                    self.unify_type_params(t1, t2, map);
                }
                self.unify_type_params(&r1.ty, &r2.ty, map);
            }
            _ => {}
        }
    }

    fn default_literal_ty(&self, ty: &Ty) -> Ty {
        match ty {
            Ty::IntVar => Ty::Prim(PrimTy::I64),
            Ty::FloatVar => Ty::Prim(PrimTy::F64),
            Ty::StrLit => Ty::Prim(PrimTy::StaticStr),
            other => other.clone(),
        }
    }

    fn is_assignable(&self, got: &Ty, expected: &Ty) -> bool {
        if got.is_error() || expected.is_error() || got.is_never() {
            return true;
        }
        if got == expected {
            return true;
        }
        match (got, expected) {
            (Ty::IntVar, Ty::Prim(p)) if p.is_int() => true,
            (Ty::Prim(p), Ty::IntVar) if p.is_int() => true,
            (Ty::FloatVar, Ty::Prim(p)) if p.is_float() => true,
            (Ty::Prim(p), Ty::FloatVar) if p.is_float() => true,
            // String literal contextual typing & `static str` -> `str` subtyping (§3.1, §4.8)
            (Ty::StrLit, Ty::Prim(PrimTy::StaticStr | PrimTy::Str | PrimTy::String)) => true,
            (Ty::Prim(PrimTy::StaticStr), Ty::Prim(PrimTy::Str)) => true,
            // `None` wildcard Option<T>
            (
                Ty::Named { name: n1, args: a1 },
                Ty::Named { name: n2, args: a2 },
            ) if n1 == n2 && a1.len() == a2.len() => a1
                .iter()
                .zip(a2.iter())
                .all(|(x, y)| matches!(x, Ty::TypeParam(s) if s == "_") || self.is_assignable(x, y)),
            (Ty::Tuple(g), Ty::Tuple(e)) if g.len() == e.len() => g
                .iter()
                .zip(e.iter())
                .all(|(x, y)| self.is_assignable(x, y)),
            (Ty::Array(g, _), Ty::Named { name, args })
                if matches!(name.as_str(), "Slice" | "Vec") =>
            {
                args.first().is_some_and(|e| self.is_assignable(g, e))
            }
            (
                Ty::Fn { params: gp, ret: gr, .. },
                Ty::Fn { params: ep, ret: er, .. },
            ) if gp.len() == ep.len() => {
                gp.iter()
                    .zip(ep.iter())
                    .all(|((gm, gt), (em, et))| gm == em && self.is_assignable(gt, et))
                    && self.is_assignable(&gr.ty, &er.ty)
            }
            _ => false,
        }
    }

    fn expect_assignable(&mut self, got: &Ty, expected: &Ty, span: &Span) {
        if !self.is_assignable(got, expected) {
            self.diagnostics.push(
                Diagnostic::error(
                    "E_TYPE_MISMATCH",
                    span.clone(),
                    format!(
                        "Type mismatch: expected `{}`, found `{}`.",
                        expected.display(),
                        got.display()
                    ),
                )
                .with_context("expected", JsonValue::Str(expected.display()))
                .with_context("found", JsonValue::Str(got.display())),
            );
        }
    }
}

fn contains_type_param(ty: &Ty) -> bool {
    match ty {
        Ty::TypeParam(_) => true,
        Ty::Named { args, .. } => args.iter().any(contains_type_param),
        Ty::Tuple(elems) => elems.iter().any(contains_type_param),
        Ty::Array(elem, _) | Ty::Range(elem) => contains_type_param(elem),
        Ty::Fn { params, ret, .. } => {
            params.iter().any(|(_, t)| contains_type_param(t)) || contains_type_param(&ret.ty)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use crate::{check_files, check_single_file, CheckUnit};
    use faro_syntax::parse_file;

    #[test]
    fn contextual_literals_and_no_implicit_numeric_conversion() {
        let ok = "pub fn f(x: u32) -> u64 { let a: u64 = u64.from_u32(x)\n return a + 1 }\n";
        let p_ok = parse_file("ok.faro", ok);
        assert!(p_ok.diagnostics.is_empty());
        let r_ok = check_single_file("ok.faro", &p_ok.file);
        assert!(r_ok.diagnostics.is_empty(), "{:#?}", r_ok.diagnostics);

        let bad = "pub fn f(x: u32) -> u64 { return x }\n";
        let p_bad = parse_file("bad.faro", bad);
        let r_bad = check_single_file("bad.faro", &p_bad.file);
        assert!(r_bad.diagnostics.iter().any(|d| d.code == "E_TYPE_MISMATCH"));
    }

    #[test]
    fn rejects_string_plus_and_float_structural_eq() {
        let src = r#"
pub fn bad_ops(a: String, b: String, x: f64, y: f64) -> bool uses [Alloc] {
    let s = a + b
    return x == y
}
"#;
        let parsed = parse_file("ops.faro", src);
        let res = check_single_file("ops.faro", &parsed.file);
        let codes: Vec<&str> = res.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_NO_OP_OVERLOAD"), "{codes:?}");
        assert!(codes.contains(&"E_NO_STRUCTURAL_EQ"), "{codes:?}");
    }

    #[test]
    fn enforces_cross_module_pub_field_readonly_and_private_field_constructor() {
        let mod_a = "pub struct Acc { pub balance: u64, secret: u64 }\n";
        let mod_b = r#"
pub fn hack(inout a: Acc) {
    a.balance = 999
    let b = Acc(balance: 1, secret: 2)
}
"#;
        let pa = parse_file("a.faro", mod_a);
        let pb = parse_file("b.faro", mod_b);
        let res = check_files(&[
            CheckUnit { module_id: "a", file: &pa.file },
            CheckUnit { module_id: "b", file: &pb.file },
        ]);
        let codes: Vec<&str> = res.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_PUB_FIELD_READONLY"), "{codes:?}");
        assert!(codes.contains(&"E_STRUCT_PRIVATE_FIELD"), "{codes:?}");
    }

    #[test]
    fn supports_ref_projection_generic_store_and_mmio_volatile_only() {
        let src = r#"
pub struct Node { pub value: u64 }
pub fn read_node(store: Store<Node>, h: Handle<Node>) -> u64 {
    return match store.get(h) {
        Some(n) => n.value,
        None => 0,
    }
}
@repr(C)
pub struct Regs {
    data: Volatile<u8>,
    _pad: [u8; 3],
}
pub fn bad_mmio(regs: Mmio<Regs>) -> u8 uses [Hardware] {
    let x = regs._pad[0]
    return regs.data.read()
}
"#;
        let parsed = parse_file("proj.faro", src);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let res = check_single_file("proj.faro", &parsed.file);
        assert_eq!(res.diagnostics.len(), 1, "{:#?}", res.diagnostics);
        assert_eq!(res.diagnostics[0].code, "E_MMIO_NON_VOLATILE");
    }
}
```

- [ ] **Step 4: Run tests to verify GREEN**

Run: `RUSTFLAGS="-D warnings" cargo test -p faro-types`
Expected: `test result: ok. 13 passed; 0 failed`.

- [ ] **Step 5: Commit**

```bash
git add crates/faro-types/src/lib.rs crates/faro-types/src/checker.rs
git commit -m "feat(types): add core contextual type checker, Ref/Mmio projection, and visibility checks"
```

---

### Task 5: Error Sets, `match` Exhaustiveness & Contract Purity Tests and Edge-Case Hardening

**Files:**
- Modify: `crates/faro-types/src/checker.rs` (add focused tests covering `E_ERROR_NOT_ENUM`, `E_UNDECLARED_ERROR`, `E_ERROR_NOT_SUBSET`, `E_TRY_ON_INFALLIBLE`, `E_MATCH_NON_EXHAUSTIVE`, `E_CONTRACT_NOT_BOOL`, `E_DECREASES_NOT_INT`, `E_OLD_OUTSIDE_POSTCONDITION`, `E_CONTRACT_IMPURE`, plus any edge-case fixes surfaced by those tests)

**Interfaces:**
- Consumes: `faro_types::check_single_file`
- Produces: Verified error-set, exhaustiveness, and contract-purity checking with full unit test coverage in `crates/faro-types/src/checker.rs`.

- [ ] **Step 1: Add comprehensive unit tests for error sets, `match` exhaustiveness, and contract typing/purity to `crates/faro-types/src/checker.rs`**

Append inside `mod tests` in `crates/faro-types/src/checker.rs`:

```rust
    #[test]
    fn enforces_error_set_subset_and_fail_membership() {
        let src = r#"
pub enum E1 { A }
pub enum E2 { B }
pub struct NotAnEnum { x: u64 }

pub fn inner() -> u64 ! E1 | E2 { fail E1.A }
pub fn bad_prop() -> u64 ! E1 {
    return inner()?
}
pub fn bad_fail() -> u64 ! E1 {
    fail E2.B
}
pub fn bad_err_kind() -> u64 ! NotAnEnum {
    return 1
}
pub fn ok_prop() -> u64 ! E1 | E2 {
    return inner()?
}
"#;
        let parsed = parse_file("err.faro", src);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let res = check_single_file("err.faro", &parsed.file);
        let codes: Vec<&str> = res.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_ERROR_NOT_SUBSET"), "{codes:?}");
        assert!(codes.contains(&"E_UNDECLARED_ERROR"), "{codes:?}");
        assert!(codes.contains(&"E_ERROR_NOT_ENUM"), "{codes:?}");
        assert_eq!(res.diagnostics.len(), 3, "{:#?}", res.diagnostics);
    }

    #[test]
    fn enforces_match_exhaustiveness_on_option_enum_and_fallible() {
        let src = r#"
pub enum Color { Red, Green, Blue }
pub enum ErrA { Fail1, Fail2 }
pub fn fallible() -> u64 ! ErrA { return 1 }

pub fn bad_opt(x: Option<u64>) -> u64 {
    return match x {
        Some(v) => v,
    }
}
pub fn bad_enum(c: Color) -> u64 {
    return match c {
        Color.Red => 1,
        Color.Green => 2,
    }
}
pub fn bad_fallible() -> u64 {
    return match fallible() {
        Ok(v) => v,
        Err(ErrA.Fail1) => 0,
    }
}
"#;
        let parsed = parse_file("m.faro", src);
        assert!(parsed.diagnostics.is_empty());
        let res = check_single_file("m.faro", &parsed.file);
        let non_exh = res
            .diagnostics
            .iter()
            .filter(|d| d.code == "E_MATCH_NON_EXHAUSTIVE")
            .count();
        assert_eq!(non_exh, 3, "{:#?}", res.diagnostics);
    }

    #[test]
    fn enforces_contract_bool_purity_old_scope_and_decreases_int() {
        let src = r#"
pub fn bad_contracts(inout x: u64) -> u64 uses [Clock]
contract {
    require old(x) > 0
    ensure Clock.now() > 0
    ensure 42
} {
    while x > 0
        invariant x
        decreases true
    {
        x = x - 1
    }
    return x
}
"#;
        let parsed = parse_file("c.faro", src);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let res = check_single_file("c.faro", &parsed.file);
        let codes: Vec<&str> = res.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_OLD_OUTSIDE_POSTCONDITION"), "{codes:?}");
        assert!(codes.contains(&"E_CONTRACT_IMPURE"), "{codes:?}");
        assert!(codes.contains(&"E_CONTRACT_NOT_BOOL"), "{codes:?}");
        assert!(codes.contains(&"E_DECREASES_NOT_INT"), "{codes:?}");
    }
```

- [ ] **Step 2: Run tests and verify all 3 new test suites pass**

Run: `RUSTFLAGS="-D warnings" cargo test -p faro-types`
Expected: `test result: ok. 16 passed; 0 failed` (if any edge case surfaces, fix it in `checker.rs` and re-run).

- [ ] **Step 3: Commit**

```bash
git add crates/faro-types/src/checker.rs
git commit -m "test(types): verify error-set subset, match exhaustiveness, and contract purity rules"
```

---

### Task 6: Self-Contained Spec Corpus Integration Tests (`crates/faro-types/tests/type_corpus_tests.rs`)

**Files:**
- Create: `crates/faro-types/tests/type_corpus_tests.rs`

**Interfaces:**
- Consumes: `faro_syntax::parse_file`, `faro_types::check_single_file`, `spec/examples/valid/{01,02,06,08,09}_*.faro`
- Produces: Integration test suite proving all 5 complete spec programs (ledger contract, zero-alloc view lexer, bare-metal MMIO UART kernel, UI Signal counter view, Tier 3 `@verify find`) plus a realistic `Store+Handle` graph program type-check with **0 diagnostics**.

- [ ] **Step 1: Create `crates/faro-types/tests/type_corpus_tests.rs`**

Create `crates/faro-types/tests/type_corpus_tests.rs`:

```rust
use faro_syntax::parse_file;
use faro_types::check_single_file;
use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

#[test]
fn self_contained_spec_examples_typecheck_with_zero_diagnostics() {
    let dir = repo_root().join("spec/examples/valid");
    let self_contained = [
        "01_ledger_contract.faro",
        "02_view_lexer.faro",
        "06_kernel_uart.faro",
        "08_ui_counter_view.faro",
        "09_verify_find.faro",
    ];
    for file in self_contained {
        let path = dir.join(file);
        let src = fs::read_to_string(&path).unwrap();
        let parsed = parse_file(file, &src);
        assert!(
            parsed.diagnostics.is_empty(),
            "syntax errors in {file}: {:#?}",
            parsed.diagnostics
        );
        let checked = check_single_file(file, &parsed.file);
        assert!(
            checked.diagnostics.is_empty(),
            "type errors in {file}: {:#?}",
            checked.diagnostics
        );
    }
}

#[test]
fn store_handle_graph_program_typechecks_cleanly() {
    let src = r#"
pub struct GraphNode {
    pub weight: u64,
    pub neighbors: Vec<Handle<GraphNode>>,
}

pub fn add_node(inout store: Store<GraphNode>, weight: u64) -> Handle<GraphNode> uses [Alloc] {
    let empty: Vec<Handle<GraphNode>> = Vec.new()
    return store.insert(GraphNode(weight: weight, neighbors: empty))
}

pub fn total_neighbor_weight(store: Store<GraphNode>, h: Handle<GraphNode>) -> u64 {
    return match store.get(h) {
        None => 0,
        Some(node) => {
            let mut sum: u64 = 0
            for nh in node.neighbors {
                sum = sum + match store.get(nh) {
                    Some(n) => n.weight,
                    None => 0,
                }
            }
            sum
        }
    }
}
"#;
    let parsed = parse_file("graph.faro", src);
    assert!(parsed.diagnostics.is_empty(), "{:#?}", parsed.diagnostics);
    let checked = check_single_file("graph.faro", &parsed.file);
    assert!(checked.diagnostics.is_empty(), "{:#?}", checked.diagnostics);
}
```

- [ ] **Step 2: Run integration tests**

Run: `RUSTFLAGS="-D warnings" cargo test -p faro-types --test type_corpus_tests`
Expected: `test result: ok. 2 passed; 0 failed`.
(If any of the 5 spec files surfaces a genuine type-checker edge case — e.g. `for b in s.bytes()`, `ui.vstack(gap: 12, children: [...])`, `self.regs.lsr.read() & 0x20 == 0`, or `forall(0..xs.len(), |j| xs[j] != key)` — fix the root cause in `checker.rs` and re-run until 0 diagnostics!)

- [ ] **Step 3: Commit**

```bash
git add crates/faro-types/tests/type_corpus_tests.rs
git commit -m "test(types): add integration tests for self-contained spec examples and Store+Handle graph"
```

---

### Task 7: Wire `faro-types` into `faro-cli` (`faro check [--syntax-only] [--json]`) + End-to-End Tests

**Files:**
- Modify: `crates/faro-cli/Cargo.toml`
- Modify: `crates/faro-cli/src/main.rs`
- Modify: `crates/faro-cli/tests/cli_tests.rs`

**Interfaces:**
- Consumes: `faro_types::{check_files, CheckUnit}`, `faro_syntax::parse_file_with_verified_patches`, `faro_diag::CheckReport`
- Produces: Updated `faro` binary where:
  - `faro check [--json] <paths>...` runs syntax parsing + `faro_types::check_files` (full type/value-form/error-set/contract checking)
  - `faro check --syntax-only [--json] <paths>...` runs syntax + Rustism checking only (useful for incomplete syntax fragments)

- [ ] **Step 1: Add `faro-types` to `crates/faro-cli/Cargo.toml`**

Update `crates/faro-cli/Cargo.toml`:

```toml
[package]
name = "faro-cli"
version = "0.1.0"
edition = "2021"

[[bin]]
name = "faro"
path = "src/main.rs"

[dependencies]
faro-diag = { path = "../faro-diag" }
faro-syntax = { path = "../faro-syntax" }
faro-types = { path = "../faro-types" }
```

- [ ] **Step 2: Update `crates/faro-cli/src/main.rs` to run `faro_types::check_files` by default and support `--syntax-only`**

Update `crates/faro-cli/src/main.rs`:

```rust
use faro_diag::{CheckReport, Diagnostic};
use faro_syntax::{ast, parse_file_with_verified_patches};
use faro_types::{check_files, CheckUnit};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

const AI_PRIMER: &str = include_str!("../../../spec/ai-primer.md");

const USAGE: &str = "Usage:\n  faro check [--json] [--syntax-only] <file_or_dir>...\n  faro spec --ai\n  faro --version\n  faro --help";

fn print_usage_stderr() {
    eprintln!("{USAGE}");
}

fn collect_faro_paths(input: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    if !input.exists() {
        return Err(format!("Path does not exist: {}", input.display()));
    }
    if input.is_file() {
        out.push(input.to_path_buf());
        return Ok(());
    }
    let mut entries: Vec<PathBuf> = fs::read_dir(input)
        .map_err(|e| format!("Failed to read directory {}: {e}", input.display()))?
        .map(|res| res.map(|e| e.path()))
        .collect::<Result<_, _>>()
        .map_err(|e| format!("Failed to iterate {}: {e}", input.display()))?;
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_faro_paths(&path, out)?;
        } else if path.extension().and_then(|s| s.to_str()) == Some("faro") {
            out.push(path);
        }
    }
    Ok(())
}

fn run_check(args: &[String]) -> ExitCode {
    let mut json_mode = false;
    let mut syntax_only = false;
    let mut inputs: Vec<PathBuf> = Vec::new();
    for arg in args {
        if arg == "--json" {
            json_mode = true;
        } else if arg == "--syntax-only" {
            syntax_only = true;
        } else if arg.starts_with('-') {
            eprintln!("Unknown option for `faro check`: {arg}");
            print_usage_stderr();
            return ExitCode::from(2);
        } else {
            inputs.push(PathBuf::from(arg));
        }
    }
    if inputs.is_empty() {
        eprintln!("`faro check` requires at least one file or directory.");
        print_usage_stderr();
        return ExitCode::from(2);
    }

    let mut files = Vec::new();
    for input in &inputs {
        if let Err(err) = collect_faro_paths(input, &mut files) {
            eprintln!("error: {err}");
            return ExitCode::from(2);
        }
    }
    if files.is_empty() {
        eprintln!("error: no `.faro` files found in specified path(s).");
        return ExitCode::from(2);
    }

    let start = Instant::now();
    let mut all_diags: Vec<Diagnostic> = Vec::new();
    let mut parsed_files: Vec<(String, ast::File)> = Vec::new();
    for path in &files {
        let source = match fs::read_to_string(path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("error: failed to read {}: {e}", path.display());
                return ExitCode::from(2);
            }
        };
        let display_name = path.to_string_lossy().to_string();
        let res = parse_file_with_verified_patches(&display_name, &source);
        all_diags.extend(res.diagnostics);
        parsed_files.push((display_name, res.file));
    }

    if !syntax_only && all_diags.is_empty() {
        let units: Vec<CheckUnit<'_>> = parsed_files
            .iter()
            .map(|(name, file)| CheckUnit {
                module_id: name.as_str(),
                file,
            })
            .collect();
        let typed = check_files(&units);
        all_diags.extend(typed.diagnostics);
    }

    let elapsed_ms = start.elapsed().as_millis() as u64;
    let ok = all_diags.is_empty();

    if json_mode {
        let report = CheckReport {
            ok,
            elapsed_ms,
            diagnostics: all_diags,
        };
        println!("{}", report.to_json());
    } else if ok {
        println!("OK: checked {} file(s) in {elapsed_ms}ms", files.len());
    } else {
        for d in &all_diags {
            eprintln!(
                "{} [{}] {}:{}-{}: {}",
                d.severity.as_str(),
                d.code,
                d.span.file,
                d.span.start,
                d.span.end,
                d.message
            );
        }
    }

    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let Some(cmd) = args.first().map(String::as_str) else {
        print_usage_stderr();
        return ExitCode::from(2);
    };

    match cmd {
        "check" => run_check(&args[1..]),
        "spec" => {
            if args.get(1).map(String::as_str) == Some("--ai") && args.len() == 2 {
                print!("{AI_PRIMER}");
                ExitCode::SUCCESS
            } else {
                eprintln!("Usage: faro spec --ai");
                ExitCode::from(2)
            }
        }
        "--version" | "-V" => {
            println!("faro 0.1.0 (spec v0.2)");
            ExitCode::SUCCESS
        }
        "--help" | "-h" => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        other => {
            eprintln!("Unknown subcommand: {other}");
            print_usage_stderr();
            ExitCode::from(2)
        }
    }
}
```

- [ ] **Step 3: Update `crates/faro-cli/tests/cli_tests.rs` to test full type checking + `--syntax-only`**

Update `crates/faro-cli/tests/cli_tests.rs`:

```rust
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn faro_bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_faro"))
}

#[test]
fn check_syntax_only_json_succeeds_on_all_valid_syntax_examples() {
    let valid_dir = repo_root().join("spec/examples/valid");
    let out = faro_bin()
        .args(["check", "--syntax-only", "--json", valid_dir.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.starts_with(r#"{"ok":true,"elapsed_ms":"#), "{stdout}");
    assert!(stdout.trim_end().ends_with(r#","diagnostics":[]}"#), "{stdout}");
}

#[test]
fn full_check_json_succeeds_on_self_contained_spec_files_under_50ms() {
    for rel in [
        "spec/examples/valid/01_ledger_contract.faro",
        "spec/examples/valid/02_view_lexer.faro",
        "spec/examples/valid/06_kernel_uart.faro",
        "spec/examples/valid/08_ui_counter_view.faro",
        "spec/examples/valid/09_verify_find.faro",
    ] {
        let path = repo_root().join(rel);
        let out = faro_bin()
            .args(["check", "--json", path.to_str().unwrap()])
            .output()
            .unwrap();
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert_eq!(
            out.status.code(),
            Some(0),
            "full check failed on {rel}: {stdout}"
        );
        let ms_str = stdout
            .split(r#""elapsed_ms":"#)
            .nth(1)
            .unwrap()
            .split(',')
            .next()
            .unwrap();
        let ms: u64 = ms_str.parse().unwrap();
        assert!(ms < 50, "expected full single-file check < 50ms on {rel}, got {ms}ms");
    }
}

#[test]
fn full_check_json_reports_value_form_and_type_errors_with_exit_1() {
    let tmp = std::env::temp_dir().join("faro_cli_type_err_test.faro");
    fs::write(
        &tmp,
        "pub struct BadCache { key: str }\npub fn bad(x: u32) -> u64 { return x }\n",
    )
    .unwrap();
    let out = faro_bin()
        .args(["check", "--json", tmp.to_str().unwrap()])
        .output()
        .unwrap();
    let _ = fs::remove_file(&tmp);
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains(r#""ok":false"#), "{stdout}");
    assert!(stdout.contains(r#""code":"E_VIEW_IN_NON_VIEW""#), "{stdout}");
    assert!(stdout.contains(r#""code":"E_TYPE_MISMATCH""#), "{stdout}");
}

#[test]
fn check_json_reports_rustism_with_verified_patch_and_exit_1() {
    let invalid = repo_root().join("spec/examples/invalid/02_rust_brace_struct.faro");
    let out = faro_bin()
        .args(["check", "--json", invalid.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains(r#""ok":false"#), "{stdout}");
    assert!(stdout.contains(r#""code":"E_RUSTISM_BRACE_STRUCT""#), "{stdout}");
    assert!(stdout.contains(r#""verified":true"#), "{stdout}");
}

#[test]
fn spec_ai_prints_embedded_primer() {
    let out = faro_bin().args(["spec", "--ai"]).output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains("# Faro Language Primer"));
    assert!(stdout.contains("Rust \"False Friends\""));
}

#[test]
fn check_returns_exit_2_on_missing_path() {
    let out = faro_bin()
        .args(["check", "--json", "/nonexistent/does_not_exist.faro"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn help_writes_usage_to_stdout_and_errors_write_to_stderr() {
    let help = faro_bin().args(["--help"]).output().unwrap();
    assert_eq!(help.status.code(), Some(0));
    assert!(String::from_utf8(help.stdout).unwrap().contains("Usage:"));
    assert!(help.stderr.is_empty());

    let bad = faro_bin().args(["unknown-cmd"]).output().unwrap();
    assert_eq!(bad.status.code(), Some(2));
    assert!(bad.stdout.is_empty());
    assert!(String::from_utf8(bad.stderr).unwrap().contains("Usage:"));
}
```

- [ ] **Step 4: Run full workspace tests, clippy, fmt, and CLI smoke run**

Run: `cargo fmt --all -- --check && RUSTFLAGS="-D warnings" cargo test --workspace && cargo clippy --workspace --all-targets -- -D warnings && cargo run --quiet -p faro-cli -- check --json spec/examples/valid/01_ledger_contract.faro`
Expected: All tests across `faro-diag`, `faro-syntax`, `faro-types`, and `faro-cli` PASS with 0 warnings; CLI prints `{"ok":true,"elapsed_ms":...,"diagnostics":[]}`.

- [ ] **Step 5: Commit**

```bash
git add Cargo.lock crates/faro-cli
git commit -m "feat(cli): wire faro-types into faro check --json with --syntax-only flag"
```

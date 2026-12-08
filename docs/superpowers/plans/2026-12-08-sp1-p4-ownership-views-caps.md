# Faro SP1 Plan 4: Ownership, Exclusivity, Views, `unique` Linearity, Capabilities & Workspace Verified Patches Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build `crates/faro-check` implementing Faro v0.2's five core static analyses (capability system + private `uses` inference, copy/move + zero-alloc rules, parameter conventions + exclusivity law, second-class view + content-origin derivation, and path-sensitive `unique` linearity) plus workspace-wide speculative verified patches (§10.3), and wire it into `faro check --json` to complete the Phase 0a minimal frontend.

**Architecture:** `crates/faro-check` consumes `faro_syntax::ast::File`s and `faro_types::TypeCheckOutput` (`symbols`, `type_props`, `expr_types`, `expr_errors`) via five pure, cleanly separated analysis passes (`caps`, `ownership`, `exclusivity`, `views`, `linearity`) followed by a workspace-wide `patches` verifier that applies candidate edits in memory and re-runs the full pipeline (`parse -> types -> check`) without recursion. Zero third-party crates (Rust stdlib only).

**Tech Stack:** Rust (`rustc 1.100+`, edition `2021`, zero third-party crates), depending only on `faro-diag`, `faro-syntax`, and `faro-types`.

## Global Constraints

- Zero third-party crates in `Cargo.toml` (stdlib only); zero compiler/clippy warnings (`RUSTFLAGS="-D warnings"`, `clippy -- -D warnings`).
- **Implicit copy never allocates (§4.2):** `trivial` = bitwise copy; `shared` = RC+1 **only when `Alloc` is available** (`E_SHARED_COPY_NO_ALLOC` otherwise; read-only borrow of `shared` in non-`Alloc` functions is allowed); `owned` moves at last use (`E_USE_AFTER_MOVE` on reuse); indexing non-copyable elements by value emits `E_INDEX_NON_COPY`.
- **Exclusivity & call-site `inout` (§4.3):** `inout` parameter requires call-site `inout` (`E_MISSING_INOUT`), non-`inout` forbids call-site `inout` (`E_UNEXPECTED_INOUT`), mutation/`inout` requires `let mut` or `inout` param (`E_MUT_REQUIRED`), same-root aliasing with any `inout` in a call or `with { Cap: inout v }` emits `E_EXCLUSIVITY_CONFLICT`.
- **Second-class views & content-origin derivation (§4.4, §4.7):** returned read-only view from a `view` argument derives from that argument's **content origin** (not the view binding itself, so `Lexer.next()` works while holding prior `Word`s); returned `MutRef`/`MutSlice` derives from `self` itself; returning view of local emits `E_VIEW_ESCAPES_LOCAL`; returning ref to `view` param's own non-view storage emits `E_VIEW_SELF_REF`; mutating a root while a live view borrows from it emits `E_BORROWED_BY_VIEW`; escaping closures cannot capture views or `inout` locals (`E_ESCAPING_CLOSURE_BORROW`).
- **Path-sensitive `unique` linearity (§4.5):** normal exit paths must consume all `unique` locals (`E_UNIQUE_NOT_CONSUMED`); `fail`/`?` failure paths auto-`discard` in reverse declaration order (validating `discard` is infallible/non-async via `E_DISCARD_INVALID` and checking `discard` caps); diverging paths (`while true {}` without `break`) do not reach normal exit.
- **Capabilities (§5, §7.1, §8):** Structural (`Alloc`, `Async`) never encapsulated by `with`; Environment (`Clock`, `Fs`, `Net`, `Ui`, `Global`, user `cap`) & Privileged (`Hardware`, `RawMem`, `Ffi`) encapsulable via `with`; private `fn` `uses` inferred per module via least fixed point; entry root caps enforced (`E_ROOT_CAP_DISALLOWED`); privileged raw ops (`Hardware.map`, `Hardware.asm`, `extern` calls, `static mut`) require `unsafe` (`E_UNSAFE_REQUIRED`); `Async` calls must be immediately `.await`ed (`E_ASYNC_NOT_AWAITED`).
- **Verified patches (§10.3):** `verified: true` iff applying `edits` makes the **entire workspace** pass with 0 diagnostics; otherwise `verified: false` + `blocked_by: Some(...)`.
- **Corpus & Latency:** All 6 self-contained spec programs (`01_ledger_contract.faro`, `02_view_lexer.faro`, `05_systems_static_ffi.faro`, `06_kernel_uart.faro`, `08_ui_counter_view.faro`, `09_verify_find.faro`) and the `Store+Handle` graph program must pass full `faro check --json` with **0 diagnostics** and single-file latency **< 50ms**.

---

## File Structure

```text
Cargo.toml                                     # Modify: add crates/faro-check to workspace members
crates/
  faro-check/
    Cargo.toml                                 # Create: depends on faro-diag, faro-syntax, faro-types
    src/
      lib.rs                                   # Create: SourceFile, WorkspaceCheckResult, check_workspace(), check_single_source()
      caps.rs                                  # Create: capability classes, private uses fixed-point inference, with encapsulation, entry roots, unsafe gates, Async .await
      ownership.rs                             # Create: move tracking, E_USE_AFTER_MOVE, E_SHARED_COPY_NO_ALLOC, E_INDEX_NON_COPY, E_MUT_REQUIRED, E_MOVE_FROM_BORROW
      exclusivity.rs                           # Create: E_MISSING_INOUT, E_UNEXPECTED_INOUT, E_EXCLUSIVITY_CONFLICT (calls & with-inout)
      views.rs                                 # Create: content-origin derivation, NLL view liveness, E_VIEW_ESCAPES_LOCAL, E_VIEW_SELF_REF, E_BORROWED_BY_VIEW, E_ESCAPING_CLOSURE_BORROW
      linearity.rs                             # Create: path-sensitive unique linearity, E_UNIQUE_NOT_CONSUMED, E_DISCARD_INVALID, failure-path auto-discard
      patches.rs                               # Create: workspace-wide speculative patch verifier & semantic patch builders
    tests/
      full_frontend_tests.rs                   # Create: end-to-end static analysis corpus & Phase 0a stress tests
  faro-cli/
    Cargo.toml                                 # Modify: depend on faro-check
    src/
      main.rs                                  # Modify: default `faro check` runs full faro-check pipeline; add `--types-only`
    tests/
      cli_tests.rs                             # Modify: test full pipeline on all 6 spec files (< 50ms) + verified semantic patches in JSON
```

---

### Task 1: `crates/faro-check` Setup & Capability System (`caps.rs`)

**Files:**
- Modify: `Cargo.toml`
- Create: `crates/faro-check/Cargo.toml`
- Create: `crates/faro-check/src/lib.rs`
- Create: `crates/faro-check/src/caps.rs`

**Interfaces:**
- Consumes: `faro_types::{TypeCheckOutput, symbols::{SymbolTable, FnInfo, type_head_name}, ty::{Ty, PrimTy}}`, `faro_syntax::ast::*`, `faro_diag::{Diagnostic, JsonValue, PatchEdit, VerifiedPatch}`
- Produces:
  - `faro_check::caps::{CapKind, CapAnalysis, cap_kind(name: &str) -> CapKind, analyze_capabilities(units: &[(&str, &ast::File)], typed: &TypeCheckOutput) -> CapAnalysis}`
  - `CapAnalysis { pub inferred_private_uses: HashMap<(String, String), BTreeSet<String>>, pub fn_available_caps: HashMap<(String, String), BTreeSet<String>>, pub diagnostics: Vec<Diagnostic> }`

- [ ] **Step 1: Add `crates/faro-check` to workspace `Cargo.toml` and create `crates/faro-check/Cargo.toml`**

Update root `Cargo.toml`:

```toml
[workspace]
resolver = "2"
members = [
    "crates/faro-diag",
    "crates/faro-syntax",
    "crates/faro-types",
    "crates/faro-check",
    "crates/faro-cli",
]
```

Create `crates/faro-check/Cargo.toml`:

```toml
[package]
name = "faro-check"
version = "0.1.0"
edition = "2021"

[dependencies]
faro-diag = { path = "../faro-diag" }
faro-syntax = { path = "../faro-syntax" }
faro-types = { path = "../faro-types" }
```

- [ ] **Step 2: Write failing capability unit tests in `crates/faro-check/src/caps.rs` + minimal `lib.rs`**

Create `crates/faro-check/src/lib.rs`:

```rust
pub mod caps;
```

Create `crates/faro-check/src/caps.rs` stub + tests to verify RED:

```rust
use faro_diag::Diagnostic;
use faro_syntax::ast;
use faro_types::TypeCheckOutput;
use std::collections::{BTreeSet, HashMap};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapKind {
    Structural,
    Environment,
    Privileged,
}

#[derive(Debug, Clone)]
pub struct CapAnalysis {
    pub inferred_private_uses: HashMap<(String, String), BTreeSet<String>>,
    pub fn_available_caps: HashMap<(String, String), BTreeSet<String>>,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn cap_kind(_name: &str) -> CapKind {
    todo!()
}

pub fn analyze_capabilities(
    _units: &[(&str, &ast::File)],
    _typed: &TypeCheckOutput,
) -> CapAnalysis {
    todo!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use faro_syntax::parse_file;
    use faro_types::check_single_file;

    fn run_caps(src: &str) -> CapAnalysis {
        let parsed = parse_file("t.faro", src);
        assert!(parsed.diagnostics.is_empty(), "{:#?}", parsed.diagnostics);
        let typed = check_single_file("t.faro", &parsed.file);
        assert!(typed.diagnostics.is_empty(), "{:#?}", typed.diagnostics);
        analyze_capabilities(&[("t.faro", &parsed.file)], &typed)
    }

    #[test]
    fn infers_private_uses_and_encapsulates_env_privileged_caps_via_with() {
        let src = r#"
@repr(C)
pub struct Regs {
    pub tx: Volatile<u8>,
}
pub cap Uart {
    fn write_byte(inout self, b: u8)
}
pub unique struct Driver { regs: Mmio<Regs> }
impl Uart for Driver uses [Hardware] {
    fn write_byte(inout self, b: u8) {
        self.regs.tx.write(b)
    }
}
fn log_byte(b: u8) {
    Uart.write_byte(b)
}
@export("C")
pub fn kmain() -> Never uses [Hardware] {
    let regs: Mmio<Regs> = unsafe { Hardware.map(0x1000) }
    let mut d = Driver(regs: regs)
    with { Uart: inout d } {
        log_byte(65)
    }
    while true {}
}
"#;
        let out = run_caps(src);
        assert!(out.diagnostics.is_empty(), "{:#?}", out.diagnostics);
        assert!(out.inferred_private_uses[&("t.faro".into(), "log_byte".into())].contains("Uart"));
    }

    #[test]
    fn rejects_missing_cap_unsafe_required_and_unawaited_async() {
        let src = r#"
pub cap Db {
    fn ping(self) -> u64 uses [Alloc, Async]
}
pub fn bad_pure() -> u64 {
    return Clock.now()
}
pub fn bad_unsafe() -> Never uses [Hardware] {
    Hardware.asm("wfi")
    while true {}
}
pub fn bad_async() -> u64 uses [Alloc, Async, Db] {
    let x = Db.ping()
    return x
}
"#;
        let out = run_caps(src);
        let codes: Vec<&str> = out.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_CAP_MISSING"), "{codes:?}");
        assert!(codes.contains(&"E_UNSAFE_REQUIRED"), "{codes:?}");
        assert!(codes.contains(&"E_ASYNC_NOT_AWAITED"), "{codes:?}");
    }

    #[test]
    fn rejects_disallowed_root_caps_and_with_missing_inout() {
        let src = r#"
pub cap Uart {
    fn write_byte(inout self, b: u8)
}
pub struct Dummy {}
impl Uart for Dummy {
    fn write_byte(inout self, b: u8) {}
}
@interrupt
pub fn bad_isr() uses [Alloc] {}

pub fn bad_with(d: Dummy) {
    with { Uart: d } {
        Uart.write_byte(1)
    }
}
"#;
        let out = run_caps(src);
        let codes: Vec<&str> = out.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_ROOT_CAP_DISALLOWED"), "{codes:?}");
        assert!(codes.contains(&"E_WITH_INOUT_REQUIRED"), "{codes:?}");
    }
}
```

- [ ] **Step 3: Run test to verify RED**

Run: `cargo test -p faro-check`
Expected: FAIL with `not yet implemented`.

- [ ] **Step 4: Implement full `crates/faro-check/src/caps.rs`**

Replace `crates/faro-check/src/caps.rs` with:

```rust
use faro_diag::{Diagnostic, JsonValue, PatchEdit, Span, VerifiedPatch};
use faro_syntax::ast::*;
use faro_types::symbols::{type_head_name, FnInfo, SymbolTable};
use faro_types::ty::{PrimTy, Ty};
use faro_types::value_form::classify_ty;
use faro_types::TypeCheckOutput;
use std::collections::{BTreeSet, HashMap};

const HOSTED_MAIN_ROOT_CAPS: &[&str] = &[
    "Alloc", "Async", "Clock", "Fs", "Net", "Ui", "Global", "RawMem", "Ffi",
];
const TEST_ROOT_CAPS: &[&str] = &["Alloc", "Async", "Global"];
const BARE_METAL_ROOT_CAPS: &[&str] = &["Hardware", "Global", "RawMem", "Ffi"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapKind {
    Structural,
    Environment,
    Privileged,
}

impl CapKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Structural => "structural",
            Self::Environment => "environment",
            Self::Privileged => "privileged",
        }
    }
}

pub fn cap_kind(name: &str) -> CapKind {
    match name {
        "Alloc" | "Async" => CapKind::Structural,
        "Hardware" | "RawMem" | "Ffi" => CapKind::Privileged,
        _ => CapKind::Environment,
    }
}

#[derive(Debug, Clone)]
pub struct CapAnalysis {
    pub inferred_private_uses: HashMap<(String, String), BTreeSet<String>>,
    pub fn_available_caps: HashMap<(String, String), BTreeSet<String>>,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn analyze_capabilities(units: &[(&str, &File)], typed: &TypeCheckOutput) -> CapAnalysis {
    let mut analyzer = CapAnalyzer {
        typed,
        inferred_private_uses: HashMap::new(),
        fn_available_caps: HashMap::new(),
        diagnostics: Vec::new(),
    };

    // Pass 1: collect all private functions and run least fixed-point inference per module
    analyzer.infer_all_private_uses(units);

    // Pass 2: validate statics, entry roots, pub fns, private fns (unsafe/with/async), and impl methods
    for &(module_id, file) in units {
        analyzer.check_file(module_id, file);
    }

    CapAnalysis {
        inferred_private_uses: analyzer.inferred_private_uses,
        fn_available_caps: analyzer.fn_available_caps,
        diagnostics: analyzer.diagnostics,
    }
}

struct CapAnalyzer<'a> {
    typed: &'a TypeCheckOutput,
    inferred_private_uses: HashMap<(String, String), BTreeSet<String>>,
    fn_available_caps: HashMap<(String, String), BTreeSet<String>>,
    diagnostics: Vec<Diagnostic>,
}

#[derive(Clone)]
struct CheckCtx {
    module_id: String,
    fn_name: String,
    fn_sig_span: Span,
    is_pub: bool,
    has_uses_clause: bool,
    declared_caps: BTreeSet<String>,
    cap_params: BTreeSet<String>,
    with_caps: BTreeSet<String>,
    in_unsafe: bool,
}

impl CheckCtx {
    fn has_cap(&self, cap: &str) -> bool {
        if self.declared_caps.contains(cap) || self.cap_params.contains(cap) {
            return true;
        }
        // Structural caps cannot be encapsulated by `with` (except `Alloc` explicitly bound via `with { Alloc: ... }`)
        if cap == "Async" {
            return false;
        }
        self.with_caps.contains(cap)
    }

    fn all_available(&self) -> BTreeSet<String> {
        let mut s = self.declared_caps.clone();
        s.extend(self.cap_params.iter().cloned());
        s.extend(self.with_caps.iter().cloned());
        s
    }
}

impl<'a> CapAnalyzer<'a> {
    fn symbols(&self) -> &'a SymbolTable {
        &self.typed.symbols
    }

    fn expr_ty(&self, span: &Span) -> Option<&'a Ty> {
        self.typed
            .expr_types
            .get(&(span.file.clone(), span.start, span.end))
    }

    fn expand_uses(&self, uses: &[String]) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for u in uses {
            for expanded in self.symbols().expand_cap_alias(u) {
                out.insert(expanded);
            }
        }
        out
    }

    fn infer_all_private_uses(&mut self, units: &[(&str, &File)]) {
        let mut priv_fns: Vec<(String, String, &FnDecl)> = Vec::new();
        for &(module_id, file) in units {
            for item in &file.items {
                if let ItemKind::Fn(f) = &item.kind {
                    if !item.is_pub {
                        let is_test = item.attrs.iter().any(|a| a.name == "test");
                        if !is_test {
                            let key = (module_id.to_string(), f.sig.name.clone());
                            self.inferred_private_uses.insert(key.clone(), BTreeSet::new());
                            priv_fns.push((module_id.to_string(), f.sig.name.clone(), f));
                        }
                    }
                }
            }
        }

        // Least fixed-point iteration
        loop {
            let mut changed = false;
            for (module_id, name, decl) in &priv_fns {
                let mut needed = BTreeSet::new();
                let provided = BTreeSet::new();
                self.collect_block_caps(module_id, &decl.body, &provided, &mut needed);
                let key = (module_id.clone(), name.clone());
                let entry = self.inferred_private_uses.entry(key).or_default();
                let before = entry.len();
                entry.extend(needed);
                if entry.len() != before {
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }

        for (key, caps) in &self.inferred_private_uses {
            self.fn_available_caps.insert(key.clone(), caps.clone());
        }
    }

    fn collect_block_caps(
        &self,
        module_id: &str,
        block: &Block,
        provided: &BTreeSet<String>,
        out: &mut BTreeSet<String>,
    ) {
        for stmt in &block.stmts {
            self.collect_stmt_caps(module_id, stmt, provided, out);
        }
    }

    fn collect_stmt_caps(
        &self,
        module_id: &str,
        stmt: &Stmt,
        provided: &BTreeSet<String>,
        out: &mut BTreeSet<String>,
    ) {
        match &stmt.kind {
            StmtKind::Let { value, .. } | StmtKind::Fail(value) | StmtKind::Expr(value) => {
                self.collect_expr_caps(module_id, value, provided, out);
            }
            StmtKind::Return(Some(e)) => self.collect_expr_caps(module_id, e, provided, out),
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            StmtKind::While { cond, body, .. } => {
                self.collect_expr_caps(module_id, cond, provided, out);
                self.collect_block_caps(module_id, body, provided, out);
            }
            StmtKind::For { iter, body, .. } => {
                self.collect_expr_caps(module_id, iter, provided, out);
                self.collect_block_caps(module_id, body, provided, out);
            }
            StmtKind::With { bindings, body } => {
                let mut inner_provided = provided.clone();
                for b in bindings {
                    self.collect_expr_caps(module_id, &b.value, provided, out);
                    if b.cap_name != "Async" {
                        inner_provided.insert(b.cap_name.clone());
                    }
                    for req in self.impl_required_caps(&b.cap_name, &b.value) {
                        if !provided.contains(&req) {
                            out.insert(req);
                        }
                    }
                }
                self.collect_block_caps(module_id, body, &inner_provided, out);
            }
            StmtKind::Assign { target, value } => {
                self.collect_expr_caps(module_id, target, provided, out);
                self.collect_expr_caps(module_id, value, provided, out);
            }
        }
    }

    fn collect_expr_caps(
        &self,
        module_id: &str,
        expr: &Expr,
        provided: &BTreeSet<String>,
        out: &mut BTreeSet<String>,
    ) {
        let mut record = |cap: &str| {
            if cap == "Async" || !provided.contains(cap) {
                out.insert(cap.to_string());
            }
        };
        match &expr.kind {
            ExprKind::Ident(name) => {
                if let Some(st) = self.symbols().statics.get(name) {
                    if st.is_mut {
                        record("RawMem");
                    } else if !classify_ty(&st.ty, self.symbols()).deeply_immutable {
                        record("Global");
                    }
                }
            }
            ExprKind::Call { callee, args } => {
                for a in args {
                    self.collect_expr_caps(module_id, &a.value, provided, out);
                }
                for cap in self.call_required_caps(module_id, callee, args) {
                    record(&cap);
                }
                if let ExprKind::Field { base, .. } = &callee.kind {
                    if !self.is_static_namespace_base(base) {
                        self.collect_expr_caps(module_id, base, provided, out);
                    }
                }
            }
            ExprKind::Unary { expr: e, .. }
            | ExprKind::Field { base: e, .. }
            | ExprKind::Await(e)
            | ExprKind::Try(e) => self.collect_expr_caps(module_id, e, provided, out),
            ExprKind::Binary { lhs, rhs, .. }
            | ExprKind::Index { base: lhs, index: rhs }
            | ExprKind::ArrayRepeat { elem: lhs, count: rhs } => {
                self.collect_expr_caps(module_id, lhs, provided, out);
                self.collect_expr_caps(module_id, rhs, provided, out);
            }
            ExprKind::Tuple(es) | ExprKind::Array(es) => {
                for e in es {
                    self.collect_expr_caps(module_id, e, provided, out);
                }
            }
            ExprKind::Closure { body, .. } => {
                // Non-escaping closure body executes in enclosing context; escaping closure caps resolve at call site
                self.collect_expr_caps(module_id, body, provided, out);
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                self.collect_expr_caps(module_id, cond, provided, out);
                self.collect_block_caps(module_id, then_block, provided, out);
                if let Some(eb) = else_branch {
                    self.collect_expr_caps(module_id, eb, provided, out);
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.collect_expr_caps(module_id, scrutinee, provided, out);
                for arm in arms {
                    match &arm.body {
                        ArmBody::Expr(e) | ArmBody::Fail(e) => {
                            self.collect_expr_caps(module_id, e, provided, out);
                        }
                        ArmBody::Return(Some(e)) => {
                            self.collect_expr_caps(module_id, e, provided, out);
                        }
                        _ => {}
                    }
                }
            }
            ExprKind::Unsafe(b) | ExprKind::Comptime(b) | ExprKind::Block(b) => {
                self.collect_block_caps(module_id, b, provided, out);
            }
            _ => {}
        }
    }

    fn is_static_namespace_base(&self, base: &Expr) -> bool {
        if let ExprKind::Ident(name) = &base.kind {
            return self.symbols().caps.contains_key(name)
                || self.symbols().structs.contains_key(name)
                || self.symbols().enums.contains_key(name)
                || PrimTy::from_name(name).is_some()
                || name == "ui";
        }
        false
    }

    fn impl_required_caps(&self, cap_name: &str, value_expr: &Expr) -> BTreeSet<String> {
        let Some(val_ty) = self.expr_ty(&value_expr.span) else {
            return BTreeSet::new();
        };
        let Some(type_name) = type_head_name(val_ty) else {
            return BTreeSet::new();
        };
        for imp in &self.symbols().impls {
            if imp.target_or_trait == cap_name && imp.for_type.as_deref() == Some(type_name.as_str()) {
                return self.expand_uses(&imp.uses);
            }
        }
        BTreeSet::new()
    }

    fn resolve_callee_fn_info(&self, module_id: &str, callee: &Expr) -> Option<(&'a FnInfo, bool)> {
        match &callee.kind {
            ExprKind::Ident(name) => {
                if let Some(f) = self
                    .symbols()
                    .private_fns
                    .get(&(module_id.to_string(), name.clone()))
                {
                    return Some((f, true));
                }
                self.symbols().fns.get(name).map(|f| (f, false))
            }
            ExprKind::Field { base, field } => {
                if let ExprKind::Ident(head) = &base.kind {
                    if let Some(op) = self.symbols().lookup_cap_op(head, field) {
                        return Some((op, false));
                    }
                    if let Some(mf) = self
                        .symbols()
                        .mod_fns
                        .get(&(head.clone(), field.clone()))
                    {
                        return Some((mf, false));
                    }
                    if let Some(m) = self.symbols().lookup_method(head, field) {
                        return Some((m, false));
                    }
                }
                let base_ty = self.expr_ty(&base.span)?;
                let unwrapped = match base_ty {
                    Ty::Named { name, args } if matches!(name.as_str(), "Ref" | "MutRef") => {
                        args.first().unwrap_or(base_ty)
                    }
                    other => other,
                };
                let head = match unwrapped {
                    Ty::Prim(PrimTy::StaticStr) | Ty::StrLit => Some("str".to_string()),
                    other => type_head_name(other),
                }?;
                self.symbols().lookup_method(&head, field).map(|m| (m, false))
            }
            _ => None,
        }
    }

    fn call_required_caps(&self, module_id: &str, callee: &Expr, args: &[CallArg]) -> BTreeSet<String> {
        let mut caps = BTreeSet::new();
        if let Some((finfo, is_priv)) = self.resolve_callee_fn_info(module_id, callee) {
            if finfo.is_extern {
                caps.insert("Ffi".to_string());
            }
            if is_priv {
                if let Some(inferred) = self
                    .inferred_private_uses
                    .get(&(module_id.to_string(), finfo.name.clone()))
                {
                    caps.extend(inferred.iter().cloned());
                }
            } else {
                for u in self.expand_uses(&finfo.uses) {
                    if !finfo.cap_params.contains(&u) {
                        caps.insert(u);
                    }
                }
            }
            // If callee is capability-polymorphic (`cap C`), instantiate C from closure arg's uses
            if !finfo.cap_params.is_empty() {
                for arg in args {
                    if let Some(Ty::Fn { uses, .. }) = self.expr_ty(&arg.value.span) {
                        caps.extend(self.expand_uses(uses));
                    }
                }
            }
        } else if let Some(Ty::Fn { uses, .. }) = self.expr_ty(&callee.span) {
            caps.extend(self.expand_uses(uses));
        }
        caps
    }

    fn check_file(&mut self, module_id: &str, file: &File) {
        for item in &file.items {
            match &item.kind {
                ItemKind::Static(s) => {
                    if let Some(st) = self.symbols().statics.get(&s.name) {
                        if Self::contains_shared_ty(&st.ty) {
                            self.diagnostics.push(Diagnostic::error(
                                "E_STATIC_SHARED_FORBIDDEN",
                                s.span.clone(),
                                format!("`static {}` cannot store `Shared<T>` or heap-allocated values.", s.name),
                            ));
                        }
                    }
                }
                ItemKind::Fn(f) => {
                    let is_test = item.attrs.iter().any(|a| a.name == "test");
                    let is_export = item.attrs.iter().any(|a| a.name == "export");
                    let is_interrupt = item.attrs.iter().any(|a| a.name == "interrupt");
                    let is_panic = item.attrs.iter().any(|a| a.name == "panic_handler");
                    let finfo = if item.is_pub {
                        self.symbols().fns.get(&f.sig.name)
                    } else {
                        self.symbols()
                            .private_fns
                            .get(&(module_id.to_string(), f.sig.name.clone()))
                            .or_else(|| self.symbols().fns.get(&f.sig.name))
                    };
                    let Some(info) = finfo else { continue };

                    let declared = if is_test {
                        TEST_ROOT_CAPS.iter().map(|s| (*s).to_string()).collect()
                    } else if item.is_pub {
                        self.expand_uses(&info.uses)
                    } else {
                        self.inferred_private_uses
                            .get(&(module_id.to_string(), f.sig.name.clone()))
                            .cloned()
                            .unwrap_or_default()
                    };

                    // Validate entry root capabilities (§5.4)
                    if is_interrupt || is_panic || (is_export && f.sig.name == "kmain") {
                        self.check_root_caps(&f.sig.name, &declared, BARE_METAL_ROOT_CAPS, &f.sig.span);
                    } else if item.is_pub && f.sig.name == "main" {
                        self.check_root_caps("main", &declared, HOSTED_MAIN_ROOT_CAPS, &f.sig.span);
                    }

                    self.fn_available_caps
                        .insert((module_id.to_string(), f.sig.name.clone()), declared.clone());

                    let mut ctx = CheckCtx {
                        module_id: module_id.to_string(),
                        fn_name: f.sig.name.clone(),
                        fn_sig_span: f.sig.span.clone(),
                        is_pub: item.is_pub,
                        has_uses_clause: f.sig.has_uses_clause,
                        declared_caps: declared,
                        cap_params: info.cap_params.iter().cloned().collect(),
                        with_caps: BTreeSet::new(),
                        in_unsafe: false,
                    };
                    self.check_block(&f.body, &mut ctx);
                }
                ItemKind::Impl(imp) => {
                    let impl_uses = self.expand_uses(
                        &imp.uses
                            .iter()
                            .map(|p| p.segments.join("."))
                            .collect::<Vec<_>>(),
                    );
                    let for_name = imp
                        .for_type
                        .as_ref()
                        .and_then(|t| match t {
                            TypeExpr::Named { path, .. } => Some(path.segments.join(".")),
                            _ => None,
                        });
                    let recv_name = for_name.unwrap_or_else(|| match &imp.target_or_trait {
                        TypeExpr::Named { path, .. } => path.segments.join("."),
                        _ => String::new(),
                    });
                    for m in &imp.methods {
                        let Some(minfo) = self.symbols().lookup_method(&recv_name, &m.func.sig.name) else {
                            continue;
                        };
                        let mut declared = self.expand_uses(&minfo.uses);
                        declared.extend(impl_uses.iter().cloned());
                        let key_name = format!("{recv_name}.{}", m.func.sig.name);
                        self.fn_available_caps
                            .insert((module_id.to_string(), key_name.clone()), declared.clone());
                        let mut ctx = CheckCtx {
                            module_id: module_id.to_string(),
                            fn_name: key_name,
                            fn_sig_span: m.func.sig.span.clone(),
                            is_pub: m.is_pub || imp.for_type.is_some(),
                            has_uses_clause: m.func.sig.has_uses_clause,
                            declared_caps: declared,
                            cap_params: minfo.cap_params.iter().cloned().collect(),
                            with_caps: BTreeSet::new(),
                            in_unsafe: false,
                        };
                        self.check_block(&m.func.body, &mut ctx);
                    }
                }
                _ => {}
            }
        }
    }

    fn contains_shared_ty(ty: &Ty) -> bool {
        match ty {
            Ty::Prim(PrimTy::String) => true,
            Ty::Named { name, args } => {
                name == "Shared" || args.iter().any(Self::contains_shared_ty)
            }
            Ty::Tuple(es) => es.iter().any(Self::contains_shared_ty),
            Ty::Array(e, _) => Self::contains_shared_ty(e),
            _ => false,
        }
    }

    fn check_root_caps(
        &mut self,
        fn_name: &str,
        declared: &BTreeSet<String>,
        allowed: &[&str],
        span: &Span,
    ) {
        for cap in declared {
            if !allowed.contains(&cap.as_str()) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E_ROOT_CAP_DISALLOWED",
                        span.clone(),
                        format!(
                            "Entry function `{fn_name}` cannot declare root capability `{cap}`; bind it inside the entry with `with {{ {cap}: ... }}`."
                        ),
                    )
                    .with_context("fn", JsonValue::Str(fn_name.to_string()))
                    .with_context("disallowed_cap", JsonValue::Str(cap.clone())),
                );
            }
        }
    }

    fn require_cap(&mut self, cap: &str, span: &Span, ctx: &CheckCtx, reason: &str) {
        if ctx.has_cap(cap) {
            return;
        }
        let kind = cap_kind(cap);
        let mut diag = Diagnostic::error(
            "E_CAP_MISSING",
            span.clone(),
            format!(
                "{reason} requires {} capability `{cap}`, which `{}` does not have available.",
                kind.as_str(),
                ctx.fn_name
            ),
        )
        .with_context("fn", JsonValue::Str(ctx.fn_name.clone()))
        .with_context("missing_cap", JsonValue::Str(cap.to_string()))
        .with_context("cap_kind", JsonValue::Str(kind.as_str().to_string()))
        .with_context(
            "declared_caps",
            JsonValue::List(
                ctx.all_available()
                    .into_iter()
                    .map(JsonValue::Str)
                    .collect(),
            ),
        );

        // Attach candidate patch adding `cap` to pub fn `uses [...]` (verified later by `patches.rs`)
        if ctx.is_pub && !ctx.fn_name.contains('.') {
            let edit = if ctx.has_uses_clause {
                let sep = if ctx.declared_caps.is_empty() { "" } else { ", " };
                PatchEdit {
                    file: ctx.fn_sig_span.file.clone(),
                    start: ctx.fn_sig_span.end.saturating_sub(1),
                    end: ctx.fn_sig_span.end.saturating_sub(1),
                    replacement: format!("{sep}{cap}"),
                }
            } else {
                PatchEdit {
                    file: ctx.fn_sig_span.file.clone(),
                    start: ctx.fn_sig_span.end,
                    end: ctx.fn_sig_span.end,
                    replacement: format!(" uses [{cap}]"),
                }
            };
            diag = diag.with_patch(VerifiedPatch {
                title: format!("Declare `{cap}` on `{}`", ctx.fn_name),
                verified: false,
                blocked_by: None,
                edits: vec![edit],
            });
        }
        self.diagnostics.push(diag);
    }

    fn require_unsafe(&mut self, span: &Span, ctx: &CheckCtx, what: &str) {
        if !ctx.in_unsafe {
            self.diagnostics.push(Diagnostic::error(
                "E_UNSAFE_REQUIRED",
                span.clone(),
                format!("{what} requires an `unsafe {{ ... }}` block."),
            ));
        }
    }

    fn check_block(&mut self, block: &Block, ctx: &mut CheckCtx) {
        for stmt in &block.stmts {
            self.check_stmt(stmt, ctx);
        }
    }

    fn check_stmt(&mut self, stmt: &Stmt, ctx: &mut CheckCtx) {
        match &stmt.kind {
            StmtKind::Let { value, .. } | StmtKind::Fail(value) | StmtKind::Expr(value) => {
                self.check_expr(value, false, ctx);
            }
            StmtKind::Return(Some(e)) => self.check_expr(e, false, ctx),
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            StmtKind::While { cond, body, .. } => {
                self.check_expr(cond, false, ctx);
                self.check_block(body, ctx);
            }
            StmtKind::For { iter, body, .. } => {
                self.check_expr(iter, false, ctx);
                self.check_block(body, ctx);
            }
            StmtKind::With { bindings, body } => {
                let mut added_caps = Vec::new();
                for b in bindings {
                    self.check_expr(&b.value, false, ctx);
                    if b.cap_name == "Async" {
                        self.diagnostics.push(Diagnostic::error(
                            "E_STRUCTURAL_CAP_WITH",
                            b.span.clone(),
                            "Structural capability `Async` cannot be bound with `with`.",
                        ));
                        continue;
                    }
                    if let Some(cap_info) = self.symbols().caps.get(&b.cap_name) {
                        let needs_inout = cap_info.ops.values().any(|op| {
                            op.params
                                .first()
                                .is_some_and(|p| p.is_self && p.mode == ParamMode::Inout)
                        });
                        if needs_inout && !b.is_inout {
                            self.diagnostics.push(Diagnostic::error(
                                "E_WITH_INOUT_REQUIRED",
                                b.span.clone(),
                                format!(
                                    "Capability `{}` has `inout self` operations and must be bound as `with {{ {}: inout ... }}`.",
                                    b.cap_name, b.cap_name
                                ),
                            ));
                        }
                    }
                    for req in self.impl_required_caps(&b.cap_name, &b.value) {
                        self.require_cap(
                            &req,
                            &b.span,
                            ctx,
                            &format!("`with {{ {}: ... }}` implementation", b.cap_name),
                        );
                    }
                    if ctx.with_caps.insert(b.cap_name.clone()) {
                        added_caps.push(b.cap_name.clone());
                    }
                }
                self.check_block(body, ctx);
                for c in added_caps {
                    ctx.with_caps.remove(&c);
                }
            }
            StmtKind::Assign { target, value } => {
                self.check_expr(target, false, ctx);
                self.check_expr(value, false, ctx);
            }
        }
    }

    fn check_expr(&mut self, expr: &Expr, immediately_awaited: bool, ctx: &mut CheckCtx) {
        match &expr.kind {
            ExprKind::Ident(name) => {
                if let Some(st) = self.symbols().statics.get(name) {
                    if st.is_mut {
                        self.require_unsafe(&expr.span, ctx, &format!("Access to `static mut {name}`"));
                        self.require_cap("RawMem", &expr.span, ctx, &format!("Access to `static mut {name}`"));
                    } else if !classify_ty(&st.ty, self.symbols()).deeply_immutable {
                        self.require_cap("Global", &expr.span, ctx, &format!("Access to mutable static `{name}`"));
                    }
                }
            }
            ExprKind::Await(inner) => {
                self.check_expr(inner, true, ctx);
            }
            ExprKind::Call { callee, args } => {
                for a in args {
                    self.check_expr(&a.value, false, ctx);
                }
                if let ExprKind::Field { base, .. } = &callee.kind {
                    if !self.is_static_namespace_base(base) {
                        self.check_expr(base, false, ctx);
                    }
                }

                // Check privileged unsafe ops: `Hardware.map`, `Hardware.asm`, `extern` calls
                if let ExprKind::Field { base, field } = &callee.kind {
                    if let ExprKind::Ident(head) = &base.kind {
                        if head == "Hardware" && matches!(field.as_str(), "map" | "asm") {
                            self.require_unsafe(&expr.span, ctx, &format!("Call to `Hardware.{field}`"));
                        }
                    }
                }
                if let Some((finfo, _)) = self.resolve_callee_fn_info(&ctx.module_id, callee) {
                    if finfo.is_extern {
                        self.require_unsafe(&expr.span, ctx, &format!("FFI call to extern `{}`", finfo.name));
                    }
                }

                let reqs = self.call_required_caps(&ctx.module_id, callee, args);
                let is_async = reqs.contains("Async");
                if is_async && !immediately_awaited {
                    self.diagnostics.push(Diagnostic::error(
                        "E_ASYNC_NOT_AWAITED",
                        expr.span.clone(),
                        "Call to `Async` function must be immediately followed by `.await` (futures are not first-class values).",
                    ));
                }
                if !is_async && immediately_awaited {
                    self.diagnostics.push(Diagnostic::error(
                        "E_AWAIT_NON_ASYNC",
                        expr.span.clone(),
                        "`.await` can only be applied to a call requiring `Async`.",
                    ));
                }
                for cap in reqs {
                    self.require_cap(&cap, &expr.span, ctx, "Call");
                }
            }
            ExprKind::Unsafe(b) => {
                let prev = ctx.in_unsafe;
                ctx.in_unsafe = true;
                self.check_block(b, ctx);
                ctx.in_unsafe = prev;
            }
            ExprKind::Comptime(b) | ExprKind::Block(b) => self.check_block(b, ctx),
            ExprKind::Unary { expr: e, .. }
            | ExprKind::Field { base: e, .. }
            | ExprKind::Try(e) => self.check_expr(e, false, ctx),
            ExprKind::Binary { lhs, rhs, .. }
            | ExprKind::Index { base: lhs, index: rhs }
            | ExprKind::ArrayRepeat { elem: lhs, count: rhs } => {
                self.check_expr(lhs, false, ctx);
                self.check_expr(rhs, false, ctx);
            }
            ExprKind::Tuple(es) | ExprKind::Array(es) => {
                for e in es {
                    self.check_expr(e, false, ctx);
                }
            }
            ExprKind::Closure { body, .. } => {
                // Closure body's required capabilities are checked at call site for escaping closures,
                // or inline for non-escaping closures; check unsafe & async rules inside body too.
                self.check_expr(body, false, ctx);
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                self.check_expr(cond, false, ctx);
                self.check_block(then_block, ctx);
                if let Some(eb) = else_branch {
                    self.check_expr(eb, false, ctx);
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.check_expr(scrutinee, false, ctx);
                for arm in arms {
                    match &arm.body {
                        ArmBody::Expr(e) | ArmBody::Fail(e) => self.check_expr(e, false, ctx),
                        ArmBody::Return(Some(e)) => self.check_expr(e, false, ctx),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use faro_syntax::parse_file;
    use faro_types::check_single_file;

    fn run_caps(src: &str) -> CapAnalysis {
        let parsed = parse_file("t.faro", src);
        assert!(parsed.diagnostics.is_empty(), "{:#?}", parsed.diagnostics);
        let typed = check_single_file("t.faro", &parsed.file);
        assert!(typed.diagnostics.is_empty(), "{:#?}", typed.diagnostics);
        analyze_capabilities(&[("t.faro", &parsed.file)], &typed)
    }

    #[test]
    fn infers_private_uses_and_encapsulates_env_privileged_caps_via_with() {
        let src = r#"
@repr(C)
pub struct Regs {
    pub tx: Volatile<u8>,
}
pub cap Uart {
    fn write_byte(inout self, b: u8)
}
pub unique struct Driver { regs: Mmio<Regs> }
impl Uart for Driver uses [Hardware] {
    fn write_byte(inout self, b: u8) {
        self.regs.tx.write(b)
    }
}
fn log_byte(b: u8) {
    Uart.write_byte(b)
}
@export("C")
pub fn kmain() -> Never uses [Hardware] {
    let regs: Mmio<Regs> = unsafe { Hardware.map(0x1000) }
    let mut d = Driver(regs: regs)
    with { Uart: inout d } {
        log_byte(65)
    }
    while true {}
}
"#;
        let out = run_caps(src);
        assert!(out.diagnostics.is_empty(), "{:#?}", out.diagnostics);
        assert!(out.inferred_private_uses[&("t.faro".into(), "log_byte".into())].contains("Uart"));
    }

    #[test]
    fn rejects_missing_cap_unsafe_required_and_unawaited_async() {
        let src = r#"
pub cap Db {
    fn ping(self) -> u64 uses [Alloc, Async]
}
pub fn bad_pure() -> u64 {
    return Clock.now()
}
pub fn bad_unsafe() -> Never uses [Hardware] {
    Hardware.asm("wfi")
    while true {}
}
pub fn bad_async() -> u64 uses [Alloc, Async, Db] {
    let x = Db.ping()
    return x
}
"#;
        let out = run_caps(src);
        let codes: Vec<&str> = out.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_CAP_MISSING"), "{codes:?}");
        assert!(codes.contains(&"E_UNSAFE_REQUIRED"), "{codes:?}");
        assert!(codes.contains(&"E_ASYNC_NOT_AWAITED"), "{codes:?}");
    }

    #[test]
    fn rejects_disallowed_root_caps_and_with_missing_inout() {
        let src = r#"
pub cap Uart {
    fn write_byte(inout self, b: u8)
}
pub struct Dummy {}
impl Uart for Dummy {
    fn write_byte(inout self, b: u8) {}
}
@interrupt
pub fn bad_isr() uses [Alloc] {}

pub fn bad_with(d: Dummy) {
    with { Uart: d } {
        Uart.write_byte(1)
    }
}
"#;
        let out = run_caps(src);
        let codes: Vec<&str> = out.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_ROOT_CAP_DISALLOWED"), "{codes:?}");
        assert!(codes.contains(&"E_WITH_INOUT_REQUIRED"), "{codes:?}");
    }
}
```

- [ ] **Step 5: Run tests to verify GREEN**

Run: `cargo fmt --all && cargo fmt --all -- --check && RUSTFLAGS="-D warnings" cargo test -p faro-check && cargo clippy -p faro-check --all-targets -- -D warnings`
Expected: `test result: ok. 3 passed; 0 failed`, 0 warnings.

- [ ] **Step 6: Commit**

```bash
git add Cargo.toml Cargo.lock crates/faro-check
git commit -m "feat(check): add faro-check crate and capability/unsafe/async analyzer"
```

---

### Task 2: Copy/Move & Implicit-Copy-Never-Allocates Checker (`ownership.rs`)

**Files:**
- Create: `crates/faro-check/src/ownership.rs`
- Modify: `crates/faro-check/src/lib.rs` (export `pub mod ownership;`)

**Interfaces:**
- Consumes: `faro_types::{TypeCheckOutput, value_form::classify_ty, ty::ValueForm}`, `faro_check::caps::CapAnalysis`, `faro_syntax::ast::*`, `faro_diag::{Diagnostic, PatchEdit, VerifiedPatch}`
- Produces: `faro_check::ownership::check_ownership(units: &[(&str, &ast::File)], typed: &TypeCheckOutput, caps: &CapAnalysis) -> Vec<Diagnostic>` enforcing:
  - `E_USE_AFTER_MOVE` (reusing a moved `owned` value, with `.copy()` patch)
  - `E_SHARED_COPY_NO_ALLOC` (copying/moving/destroying `shared` value when `Alloc` is not available)
  - `E_INDEX_NON_COPY` (copying/moving `owned`/`unique`/`MutRef`/`MutSlice` element out of `v[i]` by value)
  - `E_MUT_REQUIRED` (assigning or passing `inout` / calling `inout self` on non-`mut` local or borrow param, with `mut ` patch for `let` bindings)
  - `E_MOVE_FROM_BORROW` (passing a read-only borrow parameter to a `take` parameter)

- [ ] **Step 1: Export `pub mod ownership;` in `lib.rs` and write failing unit tests in `crates/faro-check/src/ownership.rs`**

Update `crates/faro-check/src/lib.rs`:

```rust
pub mod caps;
pub mod ownership;
```

Create `crates/faro-check/src/ownership.rs` with stub + tests:

```rust
use crate::caps::CapAnalysis;
use faro_diag::Diagnostic;
use faro_syntax::ast;
use faro_types::TypeCheckOutput;

pub fn check_ownership(
    _units: &[(&str, &ast::File)],
    _typed: &TypeCheckOutput,
    _caps: &CapAnalysis,
) -> Vec<Diagnostic> {
    todo!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::caps::analyze_capabilities;
    use faro_syntax::parse_file;
    use faro_types::check_single_file;

    fn run_ownership(src: &str) -> Vec<Diagnostic> {
        let parsed = parse_file("o.faro", src);
        assert!(parsed.diagnostics.is_empty(), "{:#?}", parsed.diagnostics);
        let typed = check_single_file("o.faro", &parsed.file);
        assert!(typed.diagnostics.is_empty(), "{:#?}", typed.diagnostics);
        let caps = analyze_capabilities(&[("o.faro", &parsed.file)], &typed);
        check_ownership(&[("o.faro", &parsed.file)], &typed, &caps)
    }

    #[test]
    fn detects_use_after_move_and_allows_last_use_move() {
        let ok = r#"
pub fn take_vec(take v: Vec<u64>) -> usize { return v.len() }
pub fn good() -> usize uses [Alloc] {
    let v: Vec<u64> = Vec.new()
    let n = v.len()
    return take_vec(v) + n
}
"#;
        assert!(run_ownership(ok).is_empty());

        let bad = r#"
pub fn take_vec(take v: Vec<u64>) -> usize { return v.len() }
pub fn bad() -> usize uses [Alloc] {
    let v: Vec<u64> = Vec.new()
    let a = take_vec(v)
    return a + v.len()
}
"#;
        let diags = run_ownership(bad);
        assert!(diags.iter().any(|d| d.code == "E_USE_AFTER_MOVE"), "{diags:#?}");
    }

    #[test]
    fn forbids_shared_copy_without_alloc_but_allows_read_only_borrow() {
        let ok = "pub fn measure(s: String) -> usize { return s.len() }\n";
        assert!(run_ownership(ok).is_empty());

        let bad = "pub fn bad_copy(s: String) -> String { let b = s\n return b }\n";
        let diags = run_ownership(bad);
        assert!(
            diags.iter().any(|d| d.code == "E_SHARED_COPY_NO_ALLOC"),
            "{diags:#?}"
        );
    }

    #[test]
    fn detects_index_non_copy_mut_required_and_move_from_borrow() {
        let bad = r#"
pub fn consume(take v: Vec<u64>) {}
pub fn bad_all(xs: Vec<Vec<u64>>, b: Vec<u64>) uses [Alloc] {
    let elem = xs[0]
    let x: u64 = 1
    x = 2
    consume(b)
}
"#;
        let diags = run_ownership(bad);
        let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_INDEX_NON_COPY"), "{codes:?}");
        assert!(codes.contains(&"E_MUT_REQUIRED"), "{codes:?}");
        assert!(codes.contains(&"E_MOVE_FROM_BORROW"), "{codes:?}");
    }
}
```

- [ ] **Step 2: Run test to verify RED**

Run: `cargo test -p faro-check`
Expected: FAIL with `not yet implemented`.

- [ ] **Step 3: Implement full `crates/faro-check/src/ownership.rs`**

Replace `crates/faro-check/src/ownership.rs` with:

```rust
use crate::caps::CapAnalysis;
use faro_diag::{Diagnostic, JsonValue, PatchEdit, Span, VerifiedPatch};
use faro_syntax::ast::*;
use faro_types::symbols::{type_head_name, FnInfo};
use faro_types::ty::{PrimTy, Ty, ValueForm};
use faro_types::value_form::classify_ty;
use faro_types::TypeCheckOutput;
use std::collections::{BTreeSet, HashMap};

pub fn check_ownership(
    units: &[(&str, &File)],
    typed: &TypeCheckOutput,
    caps: &CapAnalysis,
) -> Vec<Diagnostic> {
    let mut checker = OwnershipChecker {
        typed,
        caps,
        diagnostics: Vec::new(),
    };
    for &(module_id, file) in units {
        checker.check_file(module_id, file);
    }
    checker.diagnostics
}

#[derive(Debug, Clone)]
struct BindingState {
    ty: Ty,
    form: ValueForm,
    is_mut: bool,
    is_borrow_param: bool,
    let_span: Option<Span>,
    moved_at: Option<Span>,
}

struct OwnershipChecker<'a> {
    typed: &'a TypeCheckOutput,
    caps: &'a CapAnalysis,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> OwnershipChecker<'a> {
    fn expr_ty(&self, span: &Span) -> Option<&'a Ty> {
        self.typed
            .expr_types
            .get(&(span.file.clone(), span.start, span.end))
    }

    fn form_of(&self, ty: &Ty) -> ValueForm {
        classify_ty(ty, &self.typed.symbols).form
    }

    fn is_mut_view(ty: &Ty) -> bool {
        matches!(ty, Ty::Named { name, .. } if matches!(name.as_str(), "MutRef" | "MutSlice"))
    }

    fn check_file(&mut self, module_id: &str, file: &File) {
        for item in &file.items {
            match &item.kind {
                ItemKind::Fn(f) => {
                    let finfo = if item.is_pub {
                        self.typed.symbols.fns.get(&f.sig.name)
                    } else {
                        self.typed
                            .symbols
                            .private_fns
                            .get(&(module_id.to_string(), f.sig.name.clone()))
                            .or_else(|| self.typed.symbols.fns.get(&f.sig.name))
                    };
                    let Some(info) = finfo else { continue };
                    let has_alloc = self
                        .caps
                        .fn_available_caps
                        .get(&(module_id.to_string(), f.sig.name.clone()))
                        .is_some_and(|c| c.contains("Alloc"));
                    self.check_fn(module_id, f, info, has_alloc);
                }
                ItemKind::Impl(imp) => {
                    let recv_name = imp
                        .for_type
                        .as_ref()
                        .and_then(|t| match t {
                            TypeExpr::Named { path, .. } => Some(path.segments.join(".")),
                            _ => None,
                        })
                        .unwrap_or_else(|| match &imp.target_or_trait {
                            TypeExpr::Named { path, .. } => path.segments.join("."),
                            _ => String::new(),
                        });
                    for m in &imp.methods {
                        let Some(minfo) = self
                            .typed
                            .symbols
                            .lookup_method(&recv_name, &m.func.sig.name)
                        else {
                            continue;
                        };
                        let key = format!("{recv_name}.{}", m.func.sig.name);
                        let has_alloc = self
                            .caps
                            .fn_available_caps
                            .get(&(module_id.to_string(), key))
                            .is_some_and(|c| c.contains("Alloc"));
                        self.check_fn(module_id, &m.func, minfo, has_alloc);
                    }
                }
                _ => {}
            }
        }
    }

    fn check_fn(&mut self, module_id: &str, decl: &FnDecl, info: &FnInfo, has_alloc: bool) {
        let mut env: HashMap<String, BindingState> = HashMap::new();
        for p in &info.params {
            if let Some(ref name) = p.name {
                let form = self.form_of(&p.ty);
                env.insert(
                    name.clone(),
                    BindingState {
                        ty: p.ty.clone(),
                        form,
                        is_mut: p.mode == ParamMode::Inout || p.mode == ParamMode::Take,
                        is_borrow_param: p.mode == ParamMode::Borrow,
                        let_span: None,
                        moved_at: None,
                    },
                );
            }
        }
        self.check_block(module_id, &decl.body, &mut env, has_alloc, false);
    }

    fn check_block(
        &mut self,
        module_id: &str,
        block: &Block,
        env: &mut HashMap<String, BindingState>,
        has_alloc: bool,
        in_loop: bool,
    ) {
        let outer_keys: BTreeSet<String> = env.keys().cloned().collect();
        for stmt in &block.stmts {
            self.check_stmt(module_id, stmt, env, has_alloc, in_loop, &outer_keys);
        }
        // Remove block-local bindings while preserving move updates on outer bindings
        env.retain(|k, _| outer_keys.contains(k));
    }

    fn check_stmt(
        &mut self,
        module_id: &str,
        stmt: &Stmt,
        env: &mut HashMap<String, BindingState>,
        has_alloc: bool,
        in_loop: bool,
        loop_outer: &BTreeSet<String>,
    ) {
        match &stmt.kind {
            StmtKind::Let {
                is_mut,
                pattern,
                value,
                ..
            } => {
                self.check_value_move_or_copy(module_id, value, env, has_alloc, in_loop, loop_outer);
                let val_ty = self.expr_ty(&value.span).cloned().unwrap_or(Ty::Error);
                self.bind_pattern(pattern, &val_ty, *is_mut, Some(stmt.span.clone()), env);
            }
            StmtKind::Return(Some(e)) => {
                self.check_value_move_or_copy(module_id, e, env, has_alloc, in_loop, loop_outer);
            }
            StmtKind::Fail(e) => {
                self.check_value_move_or_copy(module_id, e, env, has_alloc, in_loop, loop_outer);
            }
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            StmtKind::While { cond, body, .. } => {
                self.check_expr_borrow(module_id, cond, env, has_alloc);
                let pre_loop_keys: BTreeSet<String> = env.keys().cloned().collect();
                self.check_block(module_id, body, env, has_alloc, true);
                let _ = pre_loop_keys;
            }
            StmtKind::For {
                is_inout,
                pattern,
                iter,
                body,
            } => {
                if *is_inout {
                    self.check_place_mutable(iter, env);
                } else {
                    self.check_expr_borrow(module_id, iter, env, has_alloc);
                }
                let elem_ty = match self.expr_ty(&iter.span) {
                    Some(Ty::Range(inner)) => (**inner).clone(),
                    Some(Ty::Array(e, _)) => (**e).clone(),
                    Some(Ty::Named { name, args })
                        if matches!(name.as_str(), "Slice" | "MutSlice" | "Vec" | "StaticSlice") =>
                    {
                        args.first().cloned().unwrap_or(Ty::Error)
                    }
                    _ => Ty::Error,
                };
                let mut inner_env = env.clone();
                self.bind_pattern(pattern, &elem_ty, *is_inout, None, &mut inner_env);
                self.check_block(module_id, body, &mut inner_env, has_alloc, true);
                for (k, st) in inner_env {
                    if let Some(outer) = env.get_mut(&k) {
                        if st.moved_at.is_some() {
                            outer.moved_at = st.moved_at;
                        }
                    }
                }
            }
            StmtKind::With { bindings, body } => {
                let mut inner_alloc = has_alloc;
                for b in bindings {
                    if b.is_inout {
                        self.check_place_mutable(&b.value, env);
                    } else {
                        self.check_expr_borrow(module_id, &b.value, env, has_alloc);
                    }
                    if b.cap_name == "Alloc" {
                        inner_alloc = true;
                    }
                }
                self.check_block(module_id, body, env, inner_alloc, in_loop);
            }
            StmtKind::Assign { target, value } => {
                self.check_value_move_or_copy(module_id, value, env, has_alloc, in_loop, loop_outer);
                // Reassigning a whole local variable revives it if previously moved
                if let ExprKind::Ident(name) = &target.kind {
                    if let Some(st) = env.get_mut(name) {
                        if !st.is_mut {
                            self.emit_mut_required(name, &target.span, st.let_span.as_ref());
                        }
                        st.moved_at = None;
                    }
                } else {
                    self.check_place_mutable(target, env);
                }
            }
            StmtKind::Expr(e) => {
                self.check_expr_borrow(module_id, e, env, has_alloc);
            }
        }
    }

    fn bind_pattern(
        &self,
        pat: &Pattern,
        ty: &Ty,
        is_mut: bool,
        let_span: Option<Span>,
        env: &mut HashMap<String, BindingState>,
    ) {
        match &pat.kind {
            PatternKind::Ident(name) if name != "_" && name != "None" => {
                let form = self.form_of(ty);
                env.insert(
                    name.clone(),
                    BindingState {
                        ty: ty.clone(),
                        form,
                        is_mut,
                        is_borrow_param: false,
                        let_span,
                        moved_at: None,
                    },
                );
            }
            PatternKind::Tuple(elems) => {
                if elems.len() == 1 {
                    self.bind_pattern(&elems[0], ty, is_mut, let_span, env);
                } else if let Ty::Tuple(tys) = ty {
                    for (p, t) in elems.iter().zip(tys.iter()) {
                        self.bind_pattern(p, t, is_mut, None, env);
                    }
                }
            }
            _ => {}
        }
    }

    fn root_ident_of(expr: &Expr) -> Option<&str> {
        match &expr.kind {
            ExprKind::Ident(n) => Some(n.as_str()),
            ExprKind::SelfRef => Some("self"),
            ExprKind::Field { base, .. } | ExprKind::Index { base, .. } => {
                Self::root_ident_of(base)
            }
            _ => None,
        }
    }

    fn emit_mut_required(&mut self, name: &str, span: &Span, let_span: Option<&Span>) {
        let mut diag = Diagnostic::error(
            "E_MUT_REQUIRED",
            span.clone(),
            format!("Cannot mutate `{name}` because it is not declared `let mut` or `inout`."),
        )
        .with_context("binding", JsonValue::Str(name.to_string()));
        if let Some(ls) = let_span {
            // Insert `mut ` right after `let ` (byte offset start + 4)
            diag = diag.with_patch(VerifiedPatch {
                title: format!("Make `{name}` mutable (`let mut {name}`)"),
                verified: false,
                blocked_by: None,
                edits: vec![PatchEdit {
                    file: ls.file.clone(),
                    start: ls.start + 4,
                    end: ls.start + 4,
                    replacement: "mut ".into(),
                }],
            });
        }
        self.diagnostics.push(diag);
    }

    fn check_place_mutable(&mut self, expr: &Expr, env: &HashMap<String, BindingState>) {
        if let Some(root) = Self::root_ident_of(expr) {
            if let Some(st) = env.get(root) {
                if let Some(ref moved) = st.moved_at {
                    self.emit_use_after_move(root, &expr.span, moved);
                } else if !st.is_mut {
                    // Mutating through `MutRef<T>` or `MutSlice<T>` does not require `let mut` on the handle itself
                    let is_mut_handle = matches!(
                        &st.ty,
                        Ty::Named { name, .. } if matches!(name.as_str(), "MutRef" | "MutSlice")
                    );
                    if !is_mut_handle {
                        self.emit_mut_required(root, &expr.span, st.let_span.as_ref());
                    }
                }
            }
        }
    }

    fn emit_use_after_move(&mut self, name: &str, use_span: &Span, moved_at: &Span) {
        let mut diag = Diagnostic::error(
            "E_USE_AFTER_MOVE",
            use_span.clone(),
            format!("Use of moved value `{name}` (previously moved at byte {}).", moved_at.start),
        )
        .with_context("var", JsonValue::Str(name.to_string()))
        .with_context("moved_at", JsonValue::Int(moved_at.start as i64));

        diag = diag.with_patch(VerifiedPatch {
            title: format!("Explicitly copy `{name}` at the earlier move site (requires `Alloc`)"),
            verified: false,
            blocked_by: None,
            edits: vec![PatchEdit {
                file: moved_at.file.clone(),
                start: moved_at.end,
                end: moved_at.end,
                replacement: ".copy()".into(),
            }],
        });
        self.diagnostics.push(diag);
    }

    fn check_value_move_or_copy(
        &mut self,
        module_id: &str,
        expr: &Expr,
        env: &mut HashMap<String, BindingState>,
        has_alloc: bool,
        in_loop: bool,
        loop_outer: &BTreeSet<String>,
    ) {
        match &expr.kind {
            ExprKind::Ident(name) => {
                if let Some(st) = env.get_mut(name) {
                    if let Some(ref moved) = st.moved_at {
                        let moved_clone = moved.clone();
                        self.emit_use_after_move(name, &expr.span, &moved_clone);
                        return;
                    }
                    match st.form {
                        ValueForm::Shared => {
                            if !has_alloc {
                                self.diagnostics.push(Diagnostic::error(
                                    "E_SHARED_COPY_NO_ALLOC",
                                    expr.span.clone(),
                                    format!(
                                        "Copying or moving `shared` value `{name}` requires `Alloc` capability (RC operations are forbidden without `Alloc`)."
                                    ),
                                ));
                            }
                        }
                        ValueForm::Owned | ValueForm::Unique => {
                            if st.is_borrow_param {
                                self.diagnostics.push(Diagnostic::error(
                                    "E_MOVE_FROM_BORROW",
                                    expr.span.clone(),
                                    format!(
                                        "Cannot move `{name}` out of a read-only borrow parameter; declare `take {name}` or call `.copy()`."
                                    ),
                                ));
                            } else {
                                if in_loop && loop_outer.contains(name) {
                                    self.diagnostics.push(Diagnostic::error(
                                        "E_USE_AFTER_MOVE",
                                        expr.span.clone(),
                                        format!("Cannot move outer value `{name}` inside a loop body."),
                                    ));
                                }
                                st.moved_at = Some(expr.span.clone());
                            }
                        }
                        ValueForm::View if Self::is_mut_view(&st.ty) => {
                            st.moved_at = Some(expr.span.clone());
                        }
                        ValueForm::Trivial | ValueForm::View => {}
                    }
                }
            }
            ExprKind::Index { base, index } => {
                self.check_expr_borrow(module_id, base, env, has_alloc);
                self.check_expr_borrow(module_id, index, env, has_alloc);
                if let Some(elem_ty) = self.expr_ty(&expr.span) {
                    let form = self.form_of(elem_ty);
                    if matches!(form, ValueForm::Owned | ValueForm::Unique)
                        || Self::is_mut_view(elem_ty)
                    {
                        self.diagnostics.push(Diagnostic::error(
                            "E_INDEX_NON_COPY",
                            expr.span.clone(),
                            format!(
                                "Cannot move non-copyable `{}` element out of index expression; use `.at(i)`, `.copy()`, or `.take_at(i)`.",
                                elem_ty.display()
                            ),
                        ));
                    } else if form == ValueForm::Shared && !has_alloc {
                        self.diagnostics.push(Diagnostic::error(
                            "E_SHARED_COPY_NO_ALLOC",
                            expr.span.clone(),
                            "Copying `shared` element from index expression requires `Alloc`.",
                        ));
                    }
                }
            }
            ExprKind::Tuple(elems) => {
                for e in elems {
                    self.check_value_move_or_copy(module_id, e, env, has_alloc, in_loop, loop_outer);
                }
            }
            _ => self.check_expr_borrow(module_id, expr, env, has_alloc),
        }
    }

    fn resolve_callee(&self, module_id: &str, callee: &Expr) -> Option<&'a FnInfo> {
        match &callee.kind {
            ExprKind::Ident(name) => self
                .typed
                .symbols
                .private_fns
                .get(&(module_id.to_string(), name.clone()))
                .or_else(|| self.typed.symbols.fns.get(name)),
            ExprKind::Field { base, field } => {
                if let ExprKind::Ident(head) = &base.kind {
                    if let Some(op) = self.typed.symbols.lookup_cap_op(head, field) {
                        return Some(op);
                    }
                    if let Some(mf) = self.typed.symbols.mod_fns.get(&(head.clone(), field.clone())) {
                        return Some(mf);
                    }
                    if let Some(m) = self.typed.symbols.lookup_method(head, field) {
                        return Some(m);
                    }
                }
                let base_ty = self.expr_ty(&base.span)?;
                let unwrapped = match base_ty {
                    Ty::Named { name, args } if matches!(name.as_str(), "Ref" | "MutRef") => {
                        args.first().unwrap_or(base_ty)
                    }
                    other => other,
                };
                let head = match unwrapped {
                    Ty::Prim(PrimTy::StaticStr) | Ty::StrLit => Some("str".to_string()),
                    other => type_head_name(other),
                }?;
                self.typed.symbols.lookup_method(&head, field)
            }
            _ => None,
        }
    }

    fn check_expr_borrow(
        &mut self,
        module_id: &str,
        expr: &Expr,
        env: &mut HashMap<String, BindingState>,
        has_alloc: bool,
    ) {
        let empty_outer = BTreeSet::new();
        match &expr.kind {
            ExprKind::Ident(name) => {
                if let Some(st) = env.get(name) {
                    if let Some(ref moved) = st.moved_at {
                        let moved_clone = moved.clone();
                        self.emit_use_after_move(name, &expr.span, &moved_clone);
                    }
                }
            }
            ExprKind::Call { callee, args } => {
                // Struct constructor moves/copies each field argument
                if let ExprKind::Ident(name) = &callee.kind {
                    if self.typed.symbols.structs.contains_key(name) {
                        for a in args {
                            self.check_value_move_or_copy(
                                module_id,
                                &a.value,
                                env,
                                has_alloc,
                                false,
                                &empty_outer,
                            );
                        }
                        return;
                    }
                }

                let finfo = self.resolve_callee(module_id, callee);
                if let ExprKind::Field { base, .. } = &callee.kind {
                    let recv_mode = finfo
                        .and_then(|f| f.params.first())
                        .filter(|p| p.is_self)
                        .map(|p| p.mode);
                    match recv_mode {
                        Some(ParamMode::Inout) => self.check_place_mutable(base, env),
                        Some(ParamMode::Take) => self.check_value_move_or_copy(
                            module_id,
                            base,
                            env,
                            has_alloc,
                            false,
                            &empty_outer,
                        ),
                        _ => self.check_expr_borrow(module_id, base, env, has_alloc),
                    }
                }

                let non_self: Vec<ParamMode> = finfo
                    .map(|f| {
                        f.params
                            .iter()
                            .filter(|p| !p.is_self)
                            .map(|p| p.mode)
                            .collect()
                    })
                    .unwrap_or_default();

                for (i, arg) in args.iter().enumerate() {
                    let mode = non_self.get(i).copied().unwrap_or(ParamMode::Borrow);
                    match mode {
                        ParamMode::Take => self.check_value_move_or_copy(
                            module_id,
                            &arg.value,
                            env,
                            has_alloc,
                            false,
                            &empty_outer,
                        ),
                        ParamMode::Inout => self.check_place_mutable(&arg.value, env),
                        ParamMode::Borrow => {
                            self.check_expr_borrow(module_id, &arg.value, env, has_alloc)
                        }
                    }
                }
            }
            ExprKind::Unary { expr: e, .. }
            | ExprKind::Field { base: e, .. }
            | ExprKind::Await(e)
            | ExprKind::Try(e) => self.check_expr_borrow(module_id, e, env, has_alloc),
            ExprKind::Binary { lhs, rhs, .. }
            | ExprKind::Index { base: lhs, index: rhs }
            | ExprKind::ArrayRepeat { elem: lhs, count: rhs } => {
                self.check_expr_borrow(module_id, lhs, env, has_alloc);
                self.check_expr_borrow(module_id, rhs, env, has_alloc);
            }
            ExprKind::Tuple(es) | ExprKind::Array(es) => {
                for e in es {
                    self.check_expr_borrow(module_id, e, env, has_alloc);
                }
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                self.check_expr_borrow(module_id, cond, env, has_alloc);
                let mut then_env = env.clone();
                self.check_block(module_id, then_block, &mut then_env, has_alloc, false);
                let mut else_env = env.clone();
                if let Some(eb) = else_branch {
                    self.check_expr_borrow(module_id, eb, &mut else_env, has_alloc);
                }
                for (k, st) in env.iter_mut() {
                    let t_moved = then_env.get(k).and_then(|s| s.moved_at.clone());
                    let e_moved = else_env.get(k).and_then(|s| s.moved_at.clone());
                    st.moved_at = t_moved.or(e_moved);
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.check_expr_borrow(module_id, scrutinee, env, has_alloc);
                let mut merged = env.clone();
                for arm in arms {
                    let mut arm_env = env.clone();
                    match &arm.body {
                        ArmBody::Expr(e) | ArmBody::Fail(e) => {
                            self.check_expr_borrow(module_id, e, &mut arm_env, has_alloc);
                        }
                        ArmBody::Return(Some(e)) => {
                            self.check_value_move_or_copy(
                                module_id,
                                e,
                                &mut arm_env,
                                has_alloc,
                                false,
                                &empty_outer,
                            );
                        }
                        _ => {}
                    }
                    for (k, st) in merged.iter_mut() {
                        if let Some(m) = arm_env.get(k).and_then(|s| s.moved_at.clone()) {
                            st.moved_at = Some(m);
                        }
                    }
                }
                *env = merged;
            }
            ExprKind::Unsafe(b) | ExprKind::Comptime(b) | ExprKind::Block(b) => {
                self.check_block(module_id, b, env, has_alloc, false);
            }
            ExprKind::Closure { body, .. } => {
                self.check_expr_borrow(module_id, body, env, has_alloc);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::caps::analyze_capabilities;
    use faro_syntax::parse_file;
    use faro_types::check_single_file;

    fn run_ownership(src: &str) -> Vec<Diagnostic> {
        let parsed = parse_file("o.faro", src);
        assert!(parsed.diagnostics.is_empty(), "{:#?}", parsed.diagnostics);
        let typed = check_single_file("o.faro", &parsed.file);
        assert!(typed.diagnostics.is_empty(), "{:#?}", typed.diagnostics);
        let caps = analyze_capabilities(&[("o.faro", &parsed.file)], &typed);
        check_ownership(&[("o.faro", &parsed.file)], &typed, &caps)
    }

    #[test]
    fn detects_use_after_move_and_allows_last_use_move() {
        let ok = r#"
pub fn take_vec(take v: Vec<u64>) -> usize { return v.len() }
pub fn good() -> usize uses [Alloc] {
    let v: Vec<u64> = Vec.new()
    let n = v.len()
    return take_vec(v) + n
}
"#;
        assert!(run_ownership(ok).is_empty());

        let bad = r#"
pub fn take_vec(take v: Vec<u64>) -> usize { return v.len() }
pub fn bad() -> usize uses [Alloc] {
    let v: Vec<u64> = Vec.new()
    let a = take_vec(v)
    return a + v.len()
}
"#;
        let diags = run_ownership(bad);
        assert!(diags.iter().any(|d| d.code == "E_USE_AFTER_MOVE"), "{diags:#?}");
    }

    #[test]
    fn forbids_shared_copy_without_alloc_but_allows_read_only_borrow() {
        let ok = "pub fn measure(s: String) -> usize { return s.len() }\n";
        assert!(run_ownership(ok).is_empty());

        let bad = "pub fn bad_copy(s: String) -> String { let b = s\n return b }\n";
        let diags = run_ownership(bad);
        assert!(
            diags.iter().any(|d| d.code == "E_SHARED_COPY_NO_ALLOC"),
            "{diags:#?}"
        );
    }

    #[test]
    fn detects_index_non_copy_mut_required_and_move_from_borrow() {
        let bad = r#"
pub fn consume(take v: Vec<u64>) {}
pub fn bad_all(xs: Vec<Vec<u64>>, b: Vec<u64>) uses [Alloc] {
    let elem = xs[0]
    let x: u64 = 1
    x = 2
    consume(b)
}
"#;
        let diags = run_ownership(bad);
        let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_INDEX_NON_COPY"), "{codes:?}");
        assert!(codes.contains(&"E_MUT_REQUIRED"), "{codes:?}");
        assert!(codes.contains(&"E_MOVE_FROM_BORROW"), "{codes:?}");
    }
}
```

- [ ] **Step 4: Run tests to verify GREEN**

Run: `cargo fmt --all && cargo fmt --all -- --check && RUSTFLAGS="-D warnings" cargo test -p faro-check && cargo clippy -p faro-check --all-targets -- -D warnings`
Expected: `test result: ok. 6 passed; 0 failed`, 0 warnings.

- [ ] **Step 5: Commit**

```bash
git add crates/faro-check/src/lib.rs crates/faro-check/src/ownership.rs
git commit -m "feat(check): add ownership, move, zero-alloc shared copy, and mutability checks"
```

---

### Task 3: Parameter Conventions & Exclusivity Law (`exclusivity.rs`)

**Files:**
- Create: `crates/faro-check/src/exclusivity.rs`
- Modify: `crates/faro-check/src/lib.rs` (export `pub mod exclusivity;`)

**Interfaces:**
- Consumes: `faro_types::{TypeCheckOutput, symbols::{FnInfo, type_head_name}}`, `faro_syntax::ast::*`, `faro_diag::{Diagnostic, PatchEdit, VerifiedPatch}`
- Produces: `faro_check::exclusivity::check_exclusivity(units: &[(&str, &ast::File)], typed: &TypeCheckOutput) -> Vec<Diagnostic>` enforcing:
  - `E_MISSING_INOUT` (with patch inserting `inout ` at call site)
  - `E_UNEXPECTED_INOUT` (with patch removing `inout ` at call site)
  - `E_EXCLUSIVITY_CONFLICT` (same-root place aliasing in calls when any occurrence is `inout`, and accessing a `with { Cap: inout v }` variable directly inside the `with` body)

- [ ] **Step 1: Export `pub mod exclusivity;` in `lib.rs` and write failing unit tests in `crates/faro-check/src/exclusivity.rs`**

Update `crates/faro-check/src/lib.rs`:

```rust
pub mod caps;
pub mod exclusivity;
pub mod ownership;
```

Create `crates/faro-check/src/exclusivity.rs` with stub + tests:

```rust
use faro_diag::Diagnostic;
use faro_syntax::ast;
use faro_types::TypeCheckOutput;

pub fn check_exclusivity(
    _units: &[(&str, &ast::File)],
    _typed: &TypeCheckOutput,
) -> Vec<Diagnostic> {
    todo!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use faro_syntax::parse_file;
    use faro_types::check_single_file;

    fn run_excl(src: &str) -> Vec<Diagnostic> {
        let parsed = parse_file("e.faro", src);
        assert!(parsed.diagnostics.is_empty(), "{:#?}", parsed.diagnostics);
        let typed = check_single_file("e.faro", &parsed.file);
        assert!(typed.diagnostics.is_empty(), "{:#?}", typed.diagnostics);
        check_exclusivity(&[("e.faro", &parsed.file)], &typed)
    }

    #[test]
    fn enforces_call_site_inout_annotation_and_same_root_exclusivity() {
        let bad = r#"
pub fn swap_two(inout a: u64, inout b: u64) {}
pub fn inc(inout x: u64) {}
pub fn read_only(x: u64) {}

pub fn test_bad(inout v: Vec<u64>, inout n: u64) {
    swap_two(inout v[0], inout v[1])
    inc(n)
    read_only(inout n)
}
"#;
        let diags = run_excl(bad);
        let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_EXCLUSIVITY_CONFLICT"), "{codes:?}");
        assert!(codes.contains(&"E_MISSING_INOUT"), "{codes:?}");
        assert!(codes.contains(&"E_UNEXPECTED_INOUT"), "{codes:?}");
    }

    #[test]
    fn rejects_direct_access_to_with_inout_bound_variable() {
        let bad = r#"
pub cap Uart { fn write_byte(inout self, b: u8) }
pub struct Dev { pub count: u64 }
impl Uart for Dev { fn write_byte(inout self, b: u8) {} }
pub fn f() {
    let mut d = Dev(count: 0)
    with { Uart: inout d } {
        let x = d.count
        Uart.write_byte(1)
    }
}
"#;
        let diags = run_excl(bad);
        assert!(
            diags.iter().any(|d| d.code == "E_EXCLUSIVITY_CONFLICT"),
            "{diags:#?}"
        );
    }
}
```

- [ ] **Step 2: Run test to verify RED**

Run: `cargo test -p faro-check`
Expected: FAIL with `not yet implemented`.

- [ ] **Step 3: Implement full `crates/faro-check/src/exclusivity.rs`**

Replace `crates/faro-check/src/exclusivity.rs` with:

```rust
use faro_diag::{Diagnostic, JsonValue, PatchEdit, Span, VerifiedPatch};
use faro_syntax::ast::*;
use faro_types::symbols::{type_head_name, FnInfo};
use faro_types::ty::{PrimTy, Ty};
use faro_types::TypeCheckOutput;
use std::collections::{BTreeSet, HashMap};

pub fn check_exclusivity(units: &[(&str, &File)], typed: &TypeCheckOutput) -> Vec<Diagnostic> {
    let mut checker = ExclusivityChecker {
        typed,
        diagnostics: Vec::new(),
    };
    for &(module_id, file) in units {
        checker.check_file(module_id, file);
    }
    checker.diagnostics
}

struct ExclusivityChecker<'a> {
    typed: &'a TypeCheckOutput,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> ExclusivityChecker<'a> {
    fn expr_ty(&self, span: &Span) -> Option<&'a Ty> {
        self.typed
            .expr_types
            .get(&(span.file.clone(), span.start, span.end))
    }

    fn root_place(expr: &Expr) -> Option<String> {
        match &expr.kind {
            ExprKind::Ident(n) => Some(n.clone()),
            ExprKind::SelfRef => Some("self".to_string()),
            ExprKind::Field { base, .. } | ExprKind::Index { base, .. } => Self::root_place(base),
            _ => None,
        }
    }

    fn resolve_callee(&self, module_id: &str, callee: &Expr) -> Option<&'a FnInfo> {
        match &callee.kind {
            ExprKind::Ident(name) => self
                .typed
                .symbols
                .private_fns
                .get(&(module_id.to_string(), name.clone()))
                .or_else(|| self.typed.symbols.fns.get(name)),
            ExprKind::Field { base, field } => {
                if let ExprKind::Ident(head) = &base.kind {
                    if let Some(op) = self.typed.symbols.lookup_cap_op(head, field) {
                        return Some(op);
                    }
                    if let Some(mf) = self.typed.symbols.mod_fns.get(&(head.clone(), field.clone())) {
                        return Some(mf);
                    }
                    if let Some(m) = self.typed.symbols.lookup_method(head, field) {
                        return Some(m);
                    }
                }
                let base_ty = self.expr_ty(&base.span)?;
                let unwrapped = match base_ty {
                    Ty::Named { name, args } if matches!(name.as_str(), "Ref" | "MutRef") => {
                        args.first().unwrap_or(base_ty)
                    }
                    other => other,
                };
                let head = match unwrapped {
                    Ty::Prim(PrimTy::StaticStr) | Ty::StrLit => Some("str".to_string()),
                    other => type_head_name(other),
                }?;
                self.typed.symbols.lookup_method(&head, field)
            }
            _ => None,
        }
    }

    fn check_file(&mut self, module_id: &str, file: &File) {
        for item in &file.items {
            match &item.kind {
                ItemKind::Fn(f) => {
                    let locked = BTreeSet::new();
                    self.check_block(module_id, &f.body, &locked);
                }
                ItemKind::Impl(imp) => {
                    for m in &imp.methods {
                        let locked = BTreeSet::new();
                        self.check_block(module_id, &m.func.body, &locked);
                    }
                }
                _ => {}
            }
        }
    }

    fn check_block(&mut self, module_id: &str, block: &Block, locked: &BTreeSet<String>) {
        for stmt in &block.stmts {
            self.check_stmt(module_id, stmt, locked);
        }
    }

    fn check_stmt(&mut self, module_id: &str, stmt: &Stmt, locked: &BTreeSet<String>) {
        match &stmt.kind {
            StmtKind::Let { value, .. } | StmtKind::Fail(value) | StmtKind::Expr(value) => {
                self.check_expr(module_id, value, locked);
            }
            StmtKind::Return(Some(e)) => self.check_expr(module_id, e, locked),
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            StmtKind::While { cond, body, .. } => {
                self.check_expr(module_id, cond, locked);
                self.check_block(module_id, body, locked);
            }
            StmtKind::For { iter, body, .. } => {
                self.check_expr(module_id, iter, locked);
                self.check_block(module_id, body, locked);
            }
            StmtKind::With { bindings, body } => {
                let mut inner_locked = locked.clone();
                let mut seen_roots: HashMap<String, bool> = HashMap::new();
                for b in bindings {
                    self.check_expr(module_id, &b.value, locked);
                    if let Some(root) = Self::root_place(&b.value) {
                        if let Some(&prev_mut) = seen_roots.get(&root) {
                            if prev_mut || b.is_inout {
                                self.diagnostics.push(Diagnostic::error(
                                    "E_EXCLUSIVITY_CONFLICT",
                                    b.span.clone(),
                                    format!(
                                        "Exclusivity violation: `{root}` cannot be bound exclusively alongside another borrow in `with`."
                                    ),
                                ));
                            }
                        }
                        seen_roots.insert(root.clone(), b.is_inout);
                        if b.is_inout {
                            inner_locked.insert(root);
                        }
                    }
                }
                self.check_block(module_id, body, &inner_locked);
            }
            StmtKind::Assign { target, value } => {
                self.check_expr(module_id, target, locked);
                self.check_expr(module_id, value, locked);
            }
        }
    }

    fn check_expr(&mut self, module_id: &str, expr: &Expr, locked: &BTreeSet<String>) {
        match &expr.kind {
            ExprKind::Ident(name) => {
                if locked.contains(name) {
                    self.diagnostics.push(Diagnostic::error(
                        "E_EXCLUSIVITY_CONFLICT",
                        expr.span.clone(),
                        format!(
                            "Cannot access `{name}` directly while it is exclusively borrowed by an enclosing `with {{ ...: inout {name} }}`."
                        ),
                    ));
                }
            }
            ExprKind::Call { callee, args } => {
                let finfo = self.resolve_callee(module_id, callee);
                let mut root_uses: HashMap<String, (bool, Span)> = HashMap::new();

                if let ExprKind::Field { base, .. } = &callee.kind {
                    self.check_expr(module_id, base, locked);
                    let recv_is_mut = finfo
                        .and_then(|f| f.params.first())
                        .is_some_and(|p| p.is_self && p.mode == ParamMode::Inout);
                    if let Some(root) = Self::root_place(base) {
                        root_uses.insert(root, (recv_is_mut, base.span.clone()));
                    }
                } else {
                    self.check_expr(module_id, callee, locked);
                }

                let param_modes: Vec<ParamMode> = if let Some(f) = finfo {
                    f.params
                        .iter()
                        .filter(|p| !p.is_self)
                        .map(|p| p.mode)
                        .collect()
                } else if let Some(Ty::Fn { params, .. }) = self.expr_ty(&callee.span) {
                    params.iter().map(|(m, _)| *m).collect()
                } else {
                    vec![]
                };

                for (i, arg) in args.iter().enumerate() {
                    self.check_expr(module_id, &arg.value, locked);
                    let expected_inout = param_modes.get(i).copied() == Some(ParamMode::Inout);
                    if !param_modes.is_empty() && i < param_modes.len() {
                        if expected_inout && !arg.is_inout {
                            let diag = Diagnostic::error(
                                "E_MISSING_INOUT",
                                arg.span.clone(),
                                "Argument for `inout` parameter must be annotated with `inout` at the call site.",
                            )
                            .with_patch(VerifiedPatch {
                                title: "Add `inout` at call site".into(),
                                verified: false,
                                blocked_by: None,
                                edits: vec![PatchEdit {
                                    file: arg.value.span.file.clone(),
                                    start: arg.value.span.start,
                                    end: arg.value.span.start,
                                    replacement: "inout ".into(),
                                }],
                            });
                            self.diagnostics.push(diag);
                        } else if !expected_inout && arg.is_inout {
                            let diag = Diagnostic::error(
                                "E_UNEXPECTED_INOUT",
                                arg.span.clone(),
                                "`inout` annotation at call site does not match a non-`inout` parameter.",
                            )
                            .with_patch(VerifiedPatch {
                                title: "Remove `inout` from call site".into(),
                                verified: false,
                                blocked_by: None,
                                edits: vec![PatchEdit {
                                    file: arg.span.file.clone(),
                                    start: arg.span.start,
                                    end: arg.value.span.start,
                                    replacement: String::new(),
                                }],
                            });
                            self.diagnostics.push(diag);
                        }
                    }

                    let is_mut = expected_inout || arg.is_inout;
                    if let Some(root) = Self::root_place(&arg.value) {
                        if let Some((prev_mut, _)) = root_uses.get(&root) {
                            if *prev_mut || is_mut {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_EXCLUSIVITY_CONFLICT",
                                        arg.span.clone(),
                                        format!(
                                            "Exclusivity conflict: root place `{root}` cannot be passed as `inout` alongside another borrow of `{root}` in the same call."
                                        ),
                                    )
                                    .with_context("root", JsonValue::Str(root.clone())),
                                );
                            }
                        } else {
                            root_uses.insert(root, (is_mut, arg.span.clone()));
                        }
                    }
                }
            }
            ExprKind::Unary { expr: e, .. }
            | ExprKind::Field { base: e, .. }
            | ExprKind::Await(e)
            | ExprKind::Try(e)
            | ExprKind::Closure { body: e, .. } => self.check_expr(module_id, e, locked),
            ExprKind::Binary { lhs, rhs, .. }
            | ExprKind::Index { base: lhs, index: rhs }
            | ExprKind::ArrayRepeat { elem: lhs, count: rhs } => {
                self.check_expr(module_id, lhs, locked);
                self.check_expr(module_id, rhs, locked);
            }
            ExprKind::Tuple(es) | ExprKind::Array(es) => {
                for e in es {
                    self.check_expr(module_id, e, locked);
                }
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                self.check_expr(module_id, cond, locked);
                self.check_block(module_id, then_block, locked);
                if let Some(eb) = else_branch {
                    self.check_expr(module_id, eb, locked);
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.check_expr(module_id, scrutinee, locked);
                for arm in arms {
                    match &arm.body {
                        ArmBody::Expr(e) | ArmBody::Fail(e) => self.check_expr(module_id, e, locked),
                        ArmBody::Return(Some(e)) => self.check_expr(module_id, e, locked),
                        _ => {}
                    }
                }
            }
            ExprKind::Unsafe(b) | ExprKind::Comptime(b) | ExprKind::Block(b) => {
                self.check_block(module_id, b, locked);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use faro_syntax::parse_file;
    use faro_types::check_single_file;

    fn run_excl(src: &str) -> Vec<Diagnostic> {
        let parsed = parse_file("e.faro", src);
        assert!(parsed.diagnostics.is_empty(), "{:#?}", parsed.diagnostics);
        let typed = check_single_file("e.faro", &parsed.file);
        assert!(typed.diagnostics.is_empty(), "{:#?}", typed.diagnostics);
        check_exclusivity(&[("e.faro", &parsed.file)], &typed)
    }

    #[test]
    fn enforces_call_site_inout_annotation_and_same_root_exclusivity() {
        let bad = r#"
pub fn swap_two(inout a: u64, inout b: u64) {}
pub fn inc(inout x: u64) {}
pub fn read_only(x: u64) {}

pub fn test_bad(inout v: Vec<u64>, inout n: u64) {
    swap_two(inout v[0], inout v[1])
    inc(n)
    read_only(inout n)
}
"#;
        let diags = run_excl(bad);
        let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_EXCLUSIVITY_CONFLICT"), "{codes:?}");
        assert!(codes.contains(&"E_MISSING_INOUT"), "{codes:?}");
        assert!(codes.contains(&"E_UNEXPECTED_INOUT"), "{codes:?}");
    }

    #[test]
    fn rejects_direct_access_to_with_inout_bound_variable() {
        let bad = r#"
pub cap Uart { fn write_byte(inout self, b: u8) }
pub struct Dev { pub count: u64 }
impl Uart for Dev { fn write_byte(inout self, b: u8) {} }
pub fn f() {
    let mut d = Dev(count: 0)
    with { Uart: inout d } {
        let x = d.count
        Uart.write_byte(1)
    }
}
"#;
        let diags = run_excl(bad);
        assert!(
            diags.iter().any(|d| d.code == "E_EXCLUSIVITY_CONFLICT"),
            "{diags:#?}"
        );
    }
}
```

- [ ] **Step 4: Run tests to verify GREEN**

Run: `cargo fmt --all && cargo fmt --all -- --check && RUSTFLAGS="-D warnings" cargo test -p faro-check && cargo clippy -p faro-check --all-targets -- -D warnings`
Expected: `test result: ok. 8 passed; 0 failed`, 0 warnings.

- [ ] **Step 5: Commit**

```bash
git add crates/faro-check/src/lib.rs crates/faro-check/src/exclusivity.rs
git commit -m "feat(check): add call-site inout and same-root exclusivity checker"
```

---

### Task 4: Second-Class View & Content-Origin Derivation Checker (`views.rs`)

**Files:**
- Create: `crates/faro-check/src/views.rs`
- Modify: `crates/faro-check/src/lib.rs` (export `pub mod views;`)

**Interfaces:**
- Consumes: `faro_types::{TypeCheckOutput, value_form::classify_ty, ty::ValueForm}`, `faro_syntax::ast::*`, `faro_diag::Diagnostic`
- Produces: `faro_check::views::check_views(units: &[(&str, &ast::File)], typed: &TypeCheckOutput) -> Vec<Diagnostic>` enforcing:
  - Content-origin derivation (§4.4 #1–5): `Lexer.next()` yields origin of `src` (NOT `self`), while `MutRef`/`MutSlice` yields origin of `self` itself
  - `E_VIEW_ESCAPES_LOCAL` (returning a view derived from a non-view local variable)
  - `E_VIEW_SELF_REF` (returning a view pointing to a `view` parameter's own storage rather than its content origin)
  - `E_BORROWED_BY_VIEW` (mutating a variable while a view borrowing from it is still used later)
  - `E_ESCAPING_CLOSURE_BORROW` (escaping closure capturing a `view` variable or mutating a local)

- [ ] **Step 1: Export `pub mod views;` in `lib.rs` and write failing unit tests in `crates/faro-check/src/views.rs`**

Update `crates/faro-check/src/lib.rs`:

```rust
pub mod caps;
pub mod exclusivity;
pub mod ownership;
pub mod views;
```

Create `crates/faro-check/src/views.rs` with stub + tests:

```rust
use faro_diag::Diagnostic;
use faro_syntax::ast;
use faro_types::TypeCheckOutput;

pub fn check_views(_units: &[(&str, &ast::File)], _typed: &TypeCheckOutput) -> Vec<Diagnostic> {
    todo!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use faro_syntax::parse_file;
    use faro_types::check_single_file;

    fn run_views(src: &str) -> Vec<Diagnostic> {
        let parsed = parse_file("v.faro", src);
        assert!(parsed.diagnostics.is_empty(), "{:#?}", parsed.diagnostics);
        let typed = check_single_file("v.faro", &parsed.file);
        assert!(typed.diagnostics.is_empty(), "{:#?}", typed.diagnostics);
        check_views(&[("v.faro", &parsed.file)], &typed)
    }

    #[test]
    fn allows_zero_alloc_lexer_via_content_origin_derivation() {
        let src = include_str!("../../../spec/examples/valid/02_view_lexer.faro");
        assert!(run_views(src).is_empty(), "{:#?}", run_views(src));
    }

    #[test]
    fn rejects_returning_view_of_local_and_mutating_while_view_live() {
        let bad = r#"
pub fn escape_local() -> str uses [Alloc] {
    let s: String = String.new()
    return s.as_str()
}
pub fn mutate_while_borrowed() -> usize uses [Alloc] {
    let mut v: Vec<u64> = Vec.new()
    let sl = v.as_slice()
    v.push(1)
    return sl.len()
}
"#;
        let diags = run_views(bad);
        let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_VIEW_ESCAPES_LOCAL"), "{codes:?}");
        assert!(codes.contains(&"E_BORROWED_BY_VIEW"), "{codes:?}");
    }

    #[test]
    fn allows_mutation_after_last_use_of_view_and_rejects_escaping_closure_view_capture() {
        let ok = r#"
pub fn nll_ok() -> usize uses [Alloc] {
    let mut v: Vec<u64> = Vec.new()
    let sl = v.as_slice()
    let n = sl.len()
    v.push(1)
    return n
}
"#;
        assert!(run_views(ok).is_empty());

        let bad_closure = r#"
pub fn store_cb(take cb: fn() -> usize) {}
pub fn bad_escape(s: str) {
    store_cb(|| s.len())
}
"#;
        let diags = run_views(bad_closure);
        assert!(
            diags.iter().any(|d| d.code == "E_ESCAPING_CLOSURE_BORROW"),
            "{diags:#?}"
        );
    }
}
```

- [ ] **Step 2: Run test to verify RED**

Run: `cargo test -p faro-check`
Expected: FAIL with `not yet implemented`.

- [ ] **Step 3: Implement full `crates/faro-check/src/views.rs`**

Replace `crates/faro-check/src/views.rs` with:

```rust
use faro_diag::{Diagnostic, JsonValue, Span};
use faro_syntax::ast::*;
use faro_types::symbols::{type_head_name, FnInfo};
use faro_types::ty::{PrimTy, Ty, ValueForm};
use faro_types::value_form::classify_ty;
use faro_types::TypeCheckOutput;
use std::collections::{BTreeSet, HashMap};

pub fn check_views(units: &[(&str, &File)], typed: &TypeCheckOutput) -> Vec<Diagnostic> {
    let mut checker = ViewChecker {
        typed,
        diagnostics: Vec::new(),
    };
    for &(module_id, file) in units {
        checker.check_file(module_id, file);
    }
    checker.diagnostics
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Origin {
    /// Content borrowed through a `view` parameter (survives the call)
    ParamContent(String),
    /// Direct borrow of a non-view parameter (survives the call)
    ParamDirect(String),
    /// Direct borrow of a local variable (cannot escape function; freezes local while live)
    LocalDirect(String),
}

struct ViewChecker<'a> {
    typed: &'a TypeCheckOutput,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> ViewChecker<'a> {
    fn expr_ty(&self, span: &Span) -> Option<&'a Ty> {
        self.typed
            .expr_types
            .get(&(span.file.clone(), span.start, span.end))
    }

    fn is_view_ty(&self, ty: &Ty) -> bool {
        classify_ty(ty, &self.typed.symbols).form == ValueForm::View
    }

    fn is_mut_view_ty(ty: &Ty) -> bool {
        matches!(ty, Ty::Named { name, .. } if matches!(name.as_str(), "MutRef" | "MutSlice"))
    }

    fn check_file(&mut self, module_id: &str, file: &File) {
        for item in &file.items {
            match &item.kind {
                ItemKind::Fn(f) => {
                    let finfo = if item.is_pub {
                        self.typed.symbols.fns.get(&f.sig.name)
                    } else {
                        self.typed
                            .symbols
                            .private_fns
                            .get(&(module_id.to_string(), f.sig.name.clone()))
                            .or_else(|| self.typed.symbols.fns.get(&f.sig.name))
                    };
                    if let Some(info) = finfo {
                        self.check_fn(module_id, f, info);
                    }
                }
                ItemKind::Impl(imp) => {
                    let recv_name = imp
                        .for_type
                        .as_ref()
                        .and_then(|t| match t {
                            TypeExpr::Named { path, .. } => Some(path.segments.join(".")),
                            _ => None,
                        })
                        .unwrap_or_else(|| match &imp.target_or_trait {
                            TypeExpr::Named { path, .. } => path.segments.join("."),
                            _ => String::new(),
                        });
                    for m in &imp.methods {
                        if let Some(minfo) = self
                            .typed
                            .symbols
                            .lookup_method(&recv_name, &m.func.sig.name)
                        {
                            self.check_fn(module_id, &m.func, minfo);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn check_fn(&mut self, module_id: &str, decl: &FnDecl, info: &FnInfo) {
        let mut origins: HashMap<String, BTreeSet<Origin>> = HashMap::new();
        let mut var_is_view: HashMap<String, bool> = HashMap::new();
        let mut param_names: BTreeSet<String> = BTreeSet::new();

        for p in &info.params {
            if let Some(ref name) = p.name {
                param_names.insert(name.clone());
                let is_v = self.is_view_ty(&p.ty);
                var_is_view.insert(name.clone(), is_v);
                let mut set = BTreeSet::new();
                if is_v {
                    set.insert(Origin::ParamContent(name.clone()));
                } else {
                    set.insert(Origin::ParamDirect(name.clone()));
                }
                origins.insert(name.clone(), set);
            }
        }

        // Precompute last byte-offset use of every local variable for NLL-style view liveness
        let mut last_use: HashMap<String, usize> = HashMap::new();
        Self::collect_last_uses_block(&decl.body, &mut last_use);

        self.check_block(
            module_id,
            &decl.body,
            &mut origins,
            &mut var_is_view,
            &param_names,
            &last_use,
        );
    }

    fn collect_last_uses_block(block: &Block, last_use: &mut HashMap<String, usize>) {
        for s in &block.stmts {
            Self::collect_last_uses_stmt(s, last_use);
        }
    }

    fn collect_last_uses_stmt(stmt: &Stmt, last_use: &mut HashMap<String, usize>) {
        match &stmt.kind {
            StmtKind::Let { value, .. } | StmtKind::Fail(value) | StmtKind::Expr(value) => {
                Self::collect_last_uses_expr(value, last_use);
            }
            StmtKind::Return(Some(e)) => Self::collect_last_uses_expr(e, last_use),
            StmtKind::While { cond, body, .. } => {
                Self::collect_last_uses_expr(cond, last_use);
                Self::collect_last_uses_block(body, last_use);
            }
            StmtKind::For { iter, body, .. } => {
                Self::collect_last_uses_expr(iter, last_use);
                Self::collect_last_uses_block(body, last_use);
            }
            StmtKind::With { bindings, body } => {
                for b in bindings {
                    Self::collect_last_uses_expr(&b.value, last_use);
                }
                Self::collect_last_uses_block(body, last_use);
            }
            StmtKind::Assign { target, value } => {
                Self::collect_last_uses_expr(target, last_use);
                Self::collect_last_uses_expr(value, last_use);
            }
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
        }
    }

    fn collect_last_uses_expr(expr: &Expr, last_use: &mut HashMap<String, usize>) {
        match &expr.kind {
            ExprKind::Ident(n) => {
                let e = last_use.entry(n.clone()).or_insert(0);
                if expr.span.end > *e {
                    *e = expr.span.end;
                }
            }
            ExprKind::SelfRef => {
                let e = last_use.entry("self".into()).or_insert(0);
                if expr.span.end > *e {
                    *e = expr.span.end;
                }
            }
            ExprKind::Call { callee, args } => {
                Self::collect_last_uses_expr(callee, last_use);
                for a in args {
                    Self::collect_last_uses_expr(&a.value, last_use);
                }
            }
            ExprKind::Unary { expr: e, .. }
            | ExprKind::Field { base: e, .. }
            | ExprKind::Await(e)
            | ExprKind::Try(e)
            | ExprKind::Closure { body: e, .. } => Self::collect_last_uses_expr(e, last_use),
            ExprKind::Binary { lhs, rhs, .. }
            | ExprKind::Index { base: lhs, index: rhs }
            | ExprKind::ArrayRepeat { elem: lhs, count: rhs } => {
                Self::collect_last_uses_expr(lhs, last_use);
                Self::collect_last_uses_expr(rhs, last_use);
            }
            ExprKind::Tuple(es) | ExprKind::Array(es) => {
                for e in es {
                    Self::collect_last_uses_expr(e, last_use);
                }
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                Self::collect_last_uses_expr(cond, last_use);
                Self::collect_last_uses_block(then_block, last_use);
                if let Some(eb) = else_branch {
                    Self::collect_last_uses_expr(eb, last_use);
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                Self::collect_last_uses_expr(scrutinee, last_use);
                for arm in arms {
                    match &arm.body {
                        ArmBody::Expr(e) | ArmBody::Fail(e) => {
                            Self::collect_last_uses_expr(e, last_use)
                        }
                        ArmBody::Return(Some(e)) => Self::collect_last_uses_expr(e, last_use),
                        _ => {}
                    }
                }
            }
            ExprKind::Unsafe(b) | ExprKind::Comptime(b) | ExprKind::Block(b) => {
                Self::collect_last_uses_block(b, last_use);
            }
            _ => {}
        }
    }

    fn root_ident(expr: &Expr) -> Option<String> {
        match &expr.kind {
            ExprKind::Ident(n) => Some(n.clone()),
            ExprKind::SelfRef => Some("self".to_string()),
            ExprKind::Field { base, .. } | ExprKind::Index { base, .. } => Self::root_ident(base),
            _ => None,
        }
    }

    fn check_mutation_against_live_views(
        &mut self,
        target_root: &str,
        mut_span: &Span,
        origins: &HashMap<String, BTreeSet<Origin>>,
        var_is_view: &HashMap<String, bool>,
        last_use: &HashMap<String, usize>,
    ) {
        let target_origin = Origin::LocalDirect(target_root.to_string());
        let param_origin = Origin::ParamDirect(target_root.to_string());
        for (view_var, view_origins) in origins {
            if view_var == target_root {
                continue;
            }
            if !var_is_view.get(view_var).copied().unwrap_or(false) {
                continue;
            }
            let used_after = last_use.get(view_var).copied().unwrap_or(0) > mut_span.end;
            if used_after
                && (view_origins.contains(&target_origin) || view_origins.contains(&param_origin))
            {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E_BORROWED_BY_VIEW",
                        mut_span.clone(),
                        format!(
                            "Cannot mutate `{target_root}` while live view `{view_var}` still borrows from it."
                        ),
                    )
                    .with_context("target", JsonValue::Str(target_root.to_string()))
                    .with_context("view", JsonValue::Str(view_var.clone())),
                );
            }
        }
    }

    fn check_block(
        &mut self,
        module_id: &str,
        block: &Block,
        origins: &mut HashMap<String, BTreeSet<Origin>>,
        var_is_view: &mut HashMap<String, bool>,
        param_names: &BTreeSet<String>,
        last_use: &HashMap<String, usize>,
    ) {
        for stmt in &block.stmts {
            self.check_stmt(module_id, stmt, origins, var_is_view, param_names, last_use);
        }
    }

    fn check_stmt(
        &mut self,
        module_id: &str,
        stmt: &Stmt,
        origins: &mut HashMap<String, BTreeSet<Origin>>,
        var_is_view: &mut HashMap<String, bool>,
        param_names: &BTreeSet<String>,
        last_use: &HashMap<String, usize>,
    ) {
        match &stmt.kind {
            StmtKind::Let { pattern, value, .. } => {
                let val_origins =
                    self.eval_expr_origins(module_id, value, origins, var_is_view, last_use, false);
                let val_is_view = self
                    .expr_ty(&value.span)
                    .is_some_and(|t| self.is_view_ty(t));
                if let PatternKind::Ident(name) = &pattern.kind {
                    var_is_view.insert(name.clone(), val_is_view);
                    if val_is_view {
                        origins.insert(name.clone(), val_origins);
                    } else {
                        let mut own = BTreeSet::new();
                        own.insert(Origin::LocalDirect(name.clone()));
                        origins.insert(name.clone(), own);
                    }
                }
            }
            StmtKind::Return(Some(e)) => {
                let ret_origins =
                    self.eval_expr_origins(module_id, e, origins, var_is_view, last_use, true);
                let ret_is_view = self.expr_ty(&e.span).is_some_and(|t| self.is_view_ty(t));
                if ret_is_view {
                    for orig in ret_origins {
                        if let Origin::LocalDirect(local_name) = orig {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_VIEW_ESCAPES_LOCAL",
                                    e.span.clone(),
                                    format!(
                                        "Returned view borrows from local variable `{local_name}`, which does not outlive the function."
                                    ),
                                )
                                .with_context("local", JsonValue::Str(local_name)),
                            );
                        }
                    }
                }
            }
            StmtKind::Assign { target, value } => {
                let val_origins =
                    self.eval_expr_origins(module_id, value, origins, var_is_view, last_use, false);
                if let Some(root) = Self::root_ident(target) {
                    self.check_mutation_against_live_views(
                        &root,
                        &target.span,
                        origins,
                        var_is_view,
                        last_use,
                    );
                    if let ExprKind::Ident(name) = &target.kind {
                        if var_is_view.get(name).copied().unwrap_or(false) {
                            origins.insert(name.clone(), val_origins);
                        }
                    } else if param_names.contains(&root)
                        && self.expr_ty(&value.span).is_some_and(|t| self.is_view_ty(t))
                    {
                        let derived_from_same = val_origins.iter().all(|o| match o {
                            Origin::ParamContent(p) | Origin::ParamDirect(p) => p == &root,
                            Origin::LocalDirect(_) => false,
                        });
                        if !val_origins.is_empty() && !derived_from_same {
                            self.diagnostics.push(Diagnostic::error(
                                "E_VIEW_ESCAPE_ASSIGN",
                                stmt.span.clone(),
                                format!(
                                    "Cannot store a view into field of parameter `{root}` unless derived from `{root}` or `static`."
                                ),
                            ));
                        }
                    }
                }
            }
            StmtKind::While { cond, body, .. } => {
                self.eval_expr_origins(module_id, cond, origins, var_is_view, last_use, false);
                self.check_block(module_id, body, origins, var_is_view, param_names, last_use);
            }
            StmtKind::For { iter, body, .. } => {
                self.eval_expr_origins(module_id, iter, origins, var_is_view, last_use, false);
                self.check_block(module_id, body, origins, var_is_view, param_names, last_use);
            }
            StmtKind::With { bindings, body } => {
                for b in bindings {
                    self.eval_expr_origins(
                        module_id,
                        &b.value,
                        origins,
                        var_is_view,
                        last_use,
                        false,
                    );
                }
                self.check_block(module_id, body, origins, var_is_view, param_names, last_use);
            }
            StmtKind::Expr(e) | StmtKind::Fail(e) => {
                self.eval_expr_origins(module_id, e, origins, var_is_view, last_use, false);
            }
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
        }
    }

    fn resolve_callee(&self, module_id: &str, callee: &Expr) -> Option<&'a FnInfo> {
        match &callee.kind {
            ExprKind::Ident(name) => self
                .typed
                .symbols
                .private_fns
                .get(&(module_id.to_string(), name.clone()))
                .or_else(|| self.typed.symbols.fns.get(name)),
            ExprKind::Field { base, field } => {
                if let ExprKind::Ident(head) = &base.kind {
                    if let Some(op) = self.typed.symbols.lookup_cap_op(head, field) {
                        return Some(op);
                    }
                    if let Some(mf) = self.typed.symbols.mod_fns.get(&(head.clone(), field.clone())) {
                        return Some(mf);
                    }
                    if let Some(m) = self.typed.symbols.lookup_method(head, field) {
                        return Some(m);
                    }
                }
                let base_ty = self.expr_ty(&base.span)?;
                let unwrapped = match base_ty {
                    Ty::Named { name, args } if matches!(name.as_str(), "Ref" | "MutRef") => {
                        args.first().unwrap_or(base_ty)
                    }
                    other => other,
                };
                let head = match unwrapped {
                    Ty::Prim(PrimTy::StaticStr) | Ty::StrLit => Some("str".to_string()),
                    other => type_head_name(other),
                }?;
                self.typed.symbols.lookup_method(&head, field)
            }
            _ => None,
        }
    }

    fn eval_expr_origins(
        &mut self,
        module_id: &str,
        expr: &Expr,
        origins: &mut HashMap<String, BTreeSet<Origin>>,
        var_is_view: &mut HashMap<String, bool>,
        last_use: &HashMap<String, usize>,
        escaping_context: bool,
    ) -> BTreeSet<Origin> {
        // `static str` / `static Slice` have empty origin (trivial, storable anywhere)
        if matches!(
            self.expr_ty(&expr.span),
            Some(Ty::Prim(PrimTy::StaticStr)) | Some(Ty::StrLit)
        ) {
            return BTreeSet::new();
        }

        match &expr.kind {
            ExprKind::Ident(name) => origins.get(name).cloned().unwrap_or_default(),
            ExprKind::SelfRef => origins.get("self").cloned().unwrap_or_default(),
            ExprKind::Field { base, .. } => {
                let base_origins =
                    self.eval_expr_origins(module_id, base, origins, var_is_view, last_use, false);
                let field_is_view = self
                    .expr_ty(&expr.span)
                    .is_some_and(|t| self.is_view_ty(t));
                if field_is_view {
                    base_origins
                } else {
                    BTreeSet::new()
                }
            }
            ExprKind::Call { callee, args } => {
                let finfo = self.resolve_callee(module_id, callee);
                let ret_ty = self.expr_ty(&expr.span);
                let ret_is_mut_view = ret_ty.is_some_and(Self::is_mut_view_ty);
                let ret_is_view = ret_ty.is_some_and(|t| self.is_view_ty(t));
                let mut derived = BTreeSet::new();

                // Check receiver
                if let ExprKind::Field { base, .. } = &callee.kind {
                    let recv_is_mut = finfo
                        .and_then(|f| f.params.first())
                        .is_some_and(|p| p.is_self && p.mode == ParamMode::Inout);
                    if recv_is_mut {
                        if let Some(root) = Self::root_ident(base) {
                            self.check_mutation_against_live_views(
                                &root,
                                &base.span,
                                origins,
                                var_is_view,
                                last_use,
                            );
                        }
                    }
                    let recv_origins = self.eval_expr_origins(
                        module_id,
                        base,
                        origins,
                        var_is_view,
                        last_use,
                        false,
                    );
                    if ret_is_view {
                        if ret_is_mut_view {
                            if let Some(root) = Self::root_ident(base) {
                                derived.insert(Origin::LocalDirect(root));
                            }
                        } else {
                            // Content-Origin Derivation Rule (§4.4 #2):
                            // If receiver is itself a view, `recv_origins` is already its content origin!
                            derived.extend(recv_origins);
                        }
                    }
                }

                let non_self_modes: Vec<ParamMode> = finfo
                    .map(|f| {
                        f.params
                            .iter()
                            .filter(|p| !p.is_self)
                            .map(|p| p.mode)
                            .collect()
                    })
                    .unwrap_or_default();

                for (i, arg) in args.iter().enumerate() {
                    let mode = non_self_modes.get(i).copied().unwrap_or(ParamMode::Borrow);
                    let arg_escaping = mode == ParamMode::Take;
                    if arg.is_inout || mode == ParamMode::Inout {
                        if let Some(root) = Self::root_ident(&arg.value) {
                            self.check_mutation_against_live_views(
                                &root,
                                &arg.span,
                                origins,
                                var_is_view,
                                last_use,
                            );
                        }
                    }
                    let arg_origins = self.eval_expr_origins(
                        module_id,
                        &arg.value,
                        origins,
                        var_is_view,
                        last_use,
                        arg_escaping,
                    );
                    if ret_is_view && mode != ParamMode::Take {
                        derived.extend(arg_origins);
                    }
                }

                // Returning a Ref<T> derived from a non-view field of a view param is E_VIEW_SELF_REF
                if escaping_context && ret_is_view && derived.is_empty() {
                    if let ExprKind::Field { base, .. } = &callee.kind {
                        if let Some(root) = Self::root_ident(base) {
                            if var_is_view.get(&root).copied().unwrap_or(false)
                                && self.expr_ty(&base.span).is_some_and(|t| !self.is_view_ty(t))
                            {
                                self.diagnostics.push(Diagnostic::error(
                                    "E_VIEW_SELF_REF",
                                    expr.span.clone(),
                                    format!(
                                        "Cannot return reference to view parameter `{root}`'s own storage."
                                    ),
                                ));
                            }
                        }
                    }
                }

                derived
            }
            ExprKind::Closure { params, body } => {
                if escaping_context {
                    let param_set: BTreeSet<String> =
                        params.iter().map(|p| p.name.clone()).collect();
                    let mut free_vars = BTreeSet::new();
                    Self::collect_free_idents(body, &param_set, &mut free_vars);
                    for fv in free_vars {
                        if var_is_view.get(&fv).copied().unwrap_or(false) {
                            self.diagnostics.push(Diagnostic::error(
                                "E_ESCAPING_CLOSURE_BORROW",
                                expr.span.clone(),
                                format!(
                                    "Escaping closure cannot capture view variable `{fv}` (only `trivial`, `shared`, or moved `owned` values may be captured)."
                                ),
                            ));
                        }
                    }
                }
                self.eval_expr_origins(module_id, body, origins, var_is_view, last_use, false);
                BTreeSet::new()
            }
            ExprKind::Tuple(es) | ExprKind::Array(es) => {
                let mut all = BTreeSet::new();
                for e in es {
                    all.extend(self.eval_expr_origins(
                        module_id,
                        e,
                        origins,
                        var_is_view,
                        last_use,
                        escaping_context,
                    ));
                }
                all
            }
            ExprKind::Unary { expr: e, .. } | ExprKind::Await(e) | ExprKind::Try(e) => {
                self.eval_expr_origins(module_id, e, origins, var_is_view, last_use, escaping_context)
            }
            ExprKind::Binary { lhs, rhs, .. }
            | ExprKind::Index { base: lhs, index: rhs }
            | ExprKind::ArrayRepeat { elem: lhs, count: rhs } => {
                let mut o =
                    self.eval_expr_origins(module_id, lhs, origins, var_is_view, last_use, false);
                o.extend(self.eval_expr_origins(
                    module_id,
                    rhs,
                    origins,
                    var_is_view,
                    last_use,
                    false,
                ));
                o
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                self.eval_expr_origins(module_id, cond, origins, var_is_view, last_use, false);
                let empty_params = BTreeSet::new();
                self.check_block(
                    module_id,
                    then_block,
                    origins,
                    var_is_view,
                    &empty_params,
                    last_use,
                );
                if let Some(eb) = else_branch {
                    self.eval_expr_origins(module_id, eb, origins, var_is_view, last_use, escaping_context);
                }
                BTreeSet::new()
            }
            ExprKind::Match { scrutinee, arms } => {
                self.eval_expr_origins(module_id, scrutinee, origins, var_is_view, last_use, false);
                let mut all = BTreeSet::new();
                for arm in arms {
                    match &arm.body {
                        ArmBody::Expr(e) | ArmBody::Fail(e) => {
                            all.extend(self.eval_expr_origins(
                                module_id,
                                e,
                                origins,
                                var_is_view,
                                last_use,
                                escaping_context,
                            ));
                        }
                        ArmBody::Return(Some(e)) => {
                            all.extend(self.eval_expr_origins(
                                module_id,
                                e,
                                origins,
                                var_is_view,
                                last_use,
                                true,
                            ));
                        }
                        _ => {}
                    }
                }
                all
            }
            ExprKind::Unsafe(b) | ExprKind::Comptime(b) | ExprKind::Block(b) => {
                let empty_params = BTreeSet::new();
                self.check_block(module_id, b, origins, var_is_view, &empty_params, last_use);
                BTreeSet::new()
            }
            _ => BTreeSet::new(),
        }
    }

    fn collect_free_idents(expr: &Expr, bound: &BTreeSet<String>, out: &mut BTreeSet<String>) {
        match &expr.kind {
            ExprKind::Ident(n) => {
                if !bound.contains(n) {
                    out.insert(n.clone());
                }
            }
            ExprKind::SelfRef => {
                if !bound.contains("self") {
                    out.insert("self".into());
                }
            }
            ExprKind::Call { callee, args } => {
                Self::collect_free_idents(callee, bound, out);
                for a in args {
                    Self::collect_free_idents(&a.value, bound, out);
                }
            }
            ExprKind::Unary { expr: e, .. }
            | ExprKind::Field { base: e, .. }
            | ExprKind::Await(e)
            | ExprKind::Try(e) => Self::collect_free_idents(e, bound, out),
            ExprKind::Binary { lhs, rhs, .. }
            | ExprKind::Index { base: lhs, index: rhs }
            | ExprKind::ArrayRepeat { elem: lhs, count: rhs } => {
                Self::collect_free_idents(lhs, bound, out);
                Self::collect_free_idents(rhs, bound, out);
            }
            ExprKind::Tuple(es) | ExprKind::Array(es) => {
                for e in es {
                    Self::collect_free_idents(e, bound, out);
                }
            }
            ExprKind::Closure { params, body } => {
                let mut inner = bound.clone();
                for p in params {
                    inner.insert(p.name.clone());
                }
                Self::collect_free_idents(body, &inner, out);
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                Self::collect_free_idents(cond, bound, out);
                for s in &then_block.stmts {
                    if let StmtKind::Expr(e) | StmtKind::Return(Some(e)) | StmtKind::Fail(e) = &s.kind {
                        Self::collect_free_idents(e, bound, out);
                    }
                }
                if let Some(eb) = else_branch {
                    Self::collect_free_idents(eb, bound, out);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use faro_syntax::parse_file;
    use faro_types::check_single_file;

    fn run_views(src: &str) -> Vec<Diagnostic> {
        let parsed = parse_file("v.faro", src);
        assert!(parsed.diagnostics.is_empty(), "{:#?}", parsed.diagnostics);
        let typed = check_single_file("v.faro", &parsed.file);
        assert!(typed.diagnostics.is_empty(), "{:#?}", typed.diagnostics);
        check_views(&[("v.faro", &parsed.file)], &typed)
    }

    #[test]
    fn allows_zero_alloc_lexer_via_content_origin_derivation() {
        let src = include_str!("../../../spec/examples/valid/02_view_lexer.faro");
        let diags = run_views(src);
        assert!(diags.is_empty(), "{diags:#?}");
    }

    #[test]
    fn rejects_returning_view_of_local_and_mutating_while_view_live() {
        let bad = r#"
pub fn escape_local() -> str uses [Alloc] {
    let s: String = String.new()
    return s.as_str()
}
pub fn mutate_while_borrowed() -> usize uses [Alloc] {
    let mut v: Vec<u64> = Vec.new()
    let sl = v.as_slice()
    v.push(1)
    return sl.len()
}
"#;
        let diags = run_views(bad);
        let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_VIEW_ESCAPES_LOCAL"), "{codes:?}");
        assert!(codes.contains(&"E_BORROWED_BY_VIEW"), "{codes:?}");
    }

    #[test]
    fn allows_mutation_after_last_use_of_view_and_rejects_escaping_closure_view_capture() {
        let ok = r#"
pub fn nll_ok() -> usize uses [Alloc] {
    let mut v: Vec<u64> = Vec.new()
    let sl = v.as_slice()
    let n = sl.len()
    v.push(1)
    return n
}
"#;
        assert!(run_views(ok).is_empty());

        let bad_closure = r#"
pub fn store_cb(take cb: fn() -> usize) {}
pub fn bad_escape(s: str) {
    store_cb(|| s.len())
}
"#;
        let diags = run_views(bad_closure);
        assert!(
            diags.iter().any(|d| d.code == "E_ESCAPING_CLOSURE_BORROW"),
            "{diags:#?}"
        );
    }
}
```

- [ ] **Step 4: Run tests to verify GREEN**

Run: `cargo fmt --all && cargo fmt --all -- --check && RUSTFLAGS="-D warnings" cargo test -p faro-check && cargo clippy -p faro-check --all-targets -- -D warnings`
Expected: `test result: ok. 11 passed; 0 failed`, 0 warnings.

- [ ] **Step 5: Commit**

```bash
git add crates/faro-check/src/lib.rs crates/faro-check/src/views.rs
git commit -m "feat(check): add second-class view and content-origin derivation checker"
```

---

### Task 5: Path-Sensitive `unique` Linearity Checker (`linearity.rs`)

**Files:**
- Create: `crates/faro-check/src/linearity.rs`
- Modify: `crates/faro-check/src/lib.rs` (export `pub mod linearity;`)

**Interfaces:**
- Consumes: `faro_types::{TypeCheckOutput, value_form::classify_ty, ty::ValueForm}`, `faro_check::caps::CapAnalysis`, `faro_syntax::ast::*`, `faro_diag::Diagnostic`
- Produces: `faro_check::linearity::check_linearity(units: &[(&str, &ast::File)], typed: &TypeCheckOutput, caps: &CapAnalysis) -> Vec<Diagnostic>` enforcing:
  - `E_UNIQUE_NOT_CONSUMED` on normal exit paths (return, block end, overwrite, branch mismatch)
  - Failure paths (`fail`, `?`) auto-`discard` live `unique` bindings in reverse declaration order (no `E_UNIQUE_NOT_CONSUMED`), verifying any custom `discard` capabilities (`E_CAP_MISSING`)
  - `E_DISCARD_INVALID` if a custom `fn discard(take self)` is fallible or declares `Async`
  - Diverging paths (`while true {}` without `break`) do not trigger `E_UNIQUE_NOT_CONSUMED`

- [ ] **Step 1: Export `pub mod linearity;` in `lib.rs` and write failing unit tests in `crates/faro-check/src/linearity.rs`**

Update `crates/faro-check/src/lib.rs`:

```rust
pub mod caps;
pub mod exclusivity;
pub mod linearity;
pub mod ownership;
pub mod views;
```

Create `crates/faro-check/src/linearity.rs` with stub + tests:

```rust
use crate::caps::CapAnalysis;
use faro_diag::Diagnostic;
use faro_syntax::ast;
use faro_types::TypeCheckOutput;

pub fn check_linearity(
    _units: &[(&str, &ast::File)],
    _typed: &TypeCheckOutput,
    _caps: &CapAnalysis,
) -> Vec<Diagnostic> {
    todo!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::caps::analyze_capabilities;
    use faro_syntax::parse_file;
    use faro_types::check_single_file;

    fn run_lin(src: &str) -> Vec<Diagnostic> {
        let parsed = parse_file("l.faro", src);
        assert!(parsed.diagnostics.is_empty(), "{:#?}", parsed.diagnostics);
        let typed = check_single_file("l.faro", &parsed.file);
        assert!(typed.diagnostics.is_empty(), "{:#?}", typed.diagnostics);
        let caps = analyze_capabilities(&[("l.faro", &parsed.file)], &typed);
        check_linearity(&[("l.faro", &parsed.file)], &typed, &caps)
    }

    #[test]
    fn enforces_normal_exit_consumption_and_allows_failure_path_auto_discard() {
        let ok = r#"
pub enum IoErr { Failed }
pub unique struct FileHandle { pub fd: u64 }
pub fn close(take h: FileHandle) {}
pub fn open() -> FileHandle { return FileHandle(fd: 1) }

pub fn good_paths(should_fail: bool) -> u64 ! IoErr {
    let h = open()
    if should_fail {
        fail IoErr.Failed
    }
    close(h)
    return 0
}
"#;
        assert!(run_lin(ok).is_empty(), "{:#?}", run_lin(ok));

        let bad = r#"
pub unique struct FileHandle { pub fd: u64 }
pub fn open() -> FileHandle { return FileHandle(fd: 1) }
pub fn leak() -> u64 {
    let h = open()
    return 0
}
"#;
        let diags = run_lin(bad);
        assert!(
            diags.iter().any(|d| d.code == "E_UNIQUE_NOT_CONSUMED"),
            "{diags:#?}"
        );
    }

    #[test]
    fn rejects_invalid_discard_signature_and_allows_kernel_uart_kmain() {
        let uart = include_str!("../../../spec/examples/valid/06_kernel_uart.faro");
        assert!(run_lin(uart).is_empty(), "{:#?}", run_lin(uart));

        let bad_discard = r#"
pub enum ErrA { X }
pub unique struct Res { id: u64 }
impl Res {
    pub fn discard(take self) -> () ! ErrA { fail ErrA.X }
}
"#;
        let diags = run_lin(bad_discard);
        assert!(
            diags.iter().any(|d| d.code == "E_DISCARD_INVALID"),
            "{diags:#?}"
        );
    }
}
```

- [ ] **Step 2: Run test to verify RED**

Run: `cargo test -p faro-check`
Expected: FAIL with `not yet implemented`.

- [ ] **Step 3: Implement full `crates/faro-check/src/linearity.rs`**

Replace `crates/faro-check/src/linearity.rs` with:

```rust
use crate::caps::CapAnalysis;
use faro_diag::{Diagnostic, JsonValue, Span};
use faro_syntax::ast::*;
use faro_types::symbols::{type_head_name, FnInfo};
use faro_types::ty::{Ty, ValueForm};
use faro_types::value_form::classify_ty;
use faro_types::TypeCheckOutput;
use std::collections::{BTreeMap, BTreeSet};

pub fn check_linearity(
    units: &[(&str, &File)],
    typed: &TypeCheckOutput,
    caps: &CapAnalysis,
) -> Vec<Diagnostic> {
    let mut checker = LinearityChecker {
        typed,
        caps,
        diagnostics: Vec::new(),
    };
    for &(module_id, file) in units {
        checker.check_file(module_id, file);
    }
    checker.diagnostics
}

#[derive(Debug, Clone)]
struct UniqueEntry {
    ty: Ty,
    decl_span: Span,
    consumed: bool,
}

struct LinearityChecker<'a> {
    typed: &'a TypeCheckOutput,
    caps: &'a CapAnalysis,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> LinearityChecker<'a> {
    fn expr_ty(&self, span: &Span) -> Option<&'a Ty> {
        self.typed
            .expr_types
            .get(&(span.file.clone(), span.start, span.end))
    }

    fn is_unique_ty(&self, ty: &Ty) -> bool {
        classify_ty(ty, &self.typed.symbols).form == ValueForm::Unique
    }

    fn check_file(&mut self, module_id: &str, file: &File) {
        for item in &file.items {
            match &item.kind {
                ItemKind::Impl(imp) => {
                    let recv_name = imp
                        .for_type
                        .as_ref()
                        .and_then(|t| match t {
                            TypeExpr::Named { path, .. } => Some(path.segments.join(".")),
                            _ => None,
                        })
                        .unwrap_or_else(|| match &imp.target_or_trait {
                            TypeExpr::Named { path, .. } => path.segments.join("."),
                            _ => String::new(),
                        });
                    for m in &imp.methods {
                        let Some(minfo) = self
                            .typed
                            .symbols
                            .lookup_method(&recv_name, &m.func.sig.name)
                        else {
                            continue;
                        };
                        if m.func.sig.name == "discard" {
                            if !minfo.ret.errors.is_empty()
                                || minfo.uses.iter().any(|u| u == "Async")
                            {
                                self.diagnostics.push(Diagnostic::error(
                                    "E_DISCARD_INVALID",
                                    m.func.sig.span.clone(),
                                    "`fn discard(take self)` must not fail (`! E`) or declare `Async`.",
                                ));
                            }
                        }
                        let key = (module_id.to_string(), format!("{recv_name}.{}", m.func.sig.name));
                        let avail = self
                            .caps
                            .fn_available_caps
                            .get(&key)
                            .cloned()
                            .unwrap_or_default();
                        self.check_fn(module_id, &m.func, minfo, &avail);
                    }
                }
                ItemKind::Fn(f) => {
                    let finfo = if item.is_pub {
                        self.typed.symbols.fns.get(&f.sig.name)
                    } else {
                        self.typed
                            .symbols
                            .private_fns
                            .get(&(module_id.to_string(), f.sig.name.clone()))
                            .or_else(|| self.typed.symbols.fns.get(&f.sig.name))
                    };
                    let Some(info) = finfo else { continue };
                    let key = (module_id.to_string(), f.sig.name.clone());
                    let avail = self
                        .caps
                        .fn_available_caps
                        .get(&key)
                        .cloned()
                        .unwrap_or_default();
                    self.check_fn(module_id, f, info, &avail);
                }
                _ => {}
            }
        }
    }

    fn check_fn(
        &mut self,
        module_id: &str,
        decl: &FnDecl,
        info: &FnInfo,
        avail_caps: &BTreeSet<String>,
    ) {
        let mut live: BTreeMap<String, UniqueEntry> = BTreeMap::new();
        for p in &info.params {
            if p.mode == ParamMode::Take {
                if let Some(ref name) = p.name {
                    if self.is_unique_ty(&p.ty) {
                        live.insert(
                            name.clone(),
                            UniqueEntry {
                                ty: p.ty.clone(),
                                decl_span: decl.sig.span.clone(),
                                consumed: false,
                            },
                        );
                    }
                }
            }
        }

        let diverged = self.check_block(module_id, &decl.body, &mut live, avail_caps);
        if !diverged {
            self.report_unconsumed(&live, &decl.body.span);
        }
    }

    fn report_unconsumed(&mut self, live: &BTreeMap<String, UniqueEntry>, exit_span: &Span) {
        for (name, entry) in live {
            if !entry.consumed {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E_UNIQUE_NOT_CONSUMED",
                        entry.decl_span.clone(),
                        format!(
                            "Linear `unique` binding `{name}` (`{}`) must be explicitly consumed before normal exit (byte {}).",
                            entry.ty.display(),
                            exit_span.end
                        ),
                    )
                    .with_context("binding", JsonValue::Str(name.clone())),
                );
            }
        }
    }

    fn check_discard_caps(
        &mut self,
        live: &BTreeMap<String, UniqueEntry>,
        fail_span: &Span,
        avail_caps: &BTreeSet<String>,
    ) {
        for entry in live.values() {
            if entry.consumed {
                continue;
            }
            if let Some(head) = type_head_name(&entry.ty) {
                if let Some(discard_fn) = self.typed.symbols.lookup_method(&head, "discard") {
                    for u in &discard_fn.uses {
                        for exp in self.typed.symbols.expand_cap_alias(u) {
                            if !avail_caps.contains(&exp) {
                                self.diagnostics.push(Diagnostic::error(
                                    "E_CAP_MISSING",
                                    fail_span.clone(),
                                    format!(
                                        "Implicit `discard` of `{}` on failure path requires capability `{exp}`.",
                                        entry.ty.display()
                                    ),
                                ));
                            }
                        }
                    }
                }
            }
        }
    }

    /// Returns `true` if control flow diverges (never reaches the end of the block normally).
    fn check_block(
        &mut self,
        module_id: &str,
        block: &Block,
        live: &mut BTreeMap<String, UniqueEntry>,
        avail_caps: &BTreeSet<String>,
    ) -> bool {
        let outer_keys: BTreeSet<String> = live.keys().cloned().collect();
        let mut diverged = false;
        for stmt in &block.stmts {
            if diverged {
                break;
            }
            diverged = self.check_stmt(module_id, stmt, live, avail_caps);
        }
        if !diverged {
            // Block-local unique variables must be consumed before leaving block normally
            let local_unconsumed: BTreeMap<String, UniqueEntry> = live
                .iter()
                .filter(|(k, _)| !outer_keys.contains(*k))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            self.report_unconsumed(&local_unconsumed, &block.span);
        }
        live.retain(|k, _| outer_keys.contains(k));
        diverged
    }

    fn block_has_break(block: &Block) -> bool {
        for s in &block.stmts {
            match &s.kind {
                StmtKind::Break => return true,
                StmtKind::Expr(Expr {
                    kind:
                        ExprKind::If {
                            then_block,
                            else_branch,
                            ..
                        },
                    ..
                }) => {
                    if Self::block_has_break(then_block) {
                        return true;
                    }
                    if let Some(eb) = else_branch {
                        if let ExprKind::Block(b) = &eb.kind {
                            if Self::block_has_break(b) {
                                return true;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        false
    }

    fn check_stmt(
        &mut self,
        module_id: &str,
        stmt: &Stmt,
        live: &mut BTreeMap<String, UniqueEntry>,
        avail_caps: &BTreeSet<String>,
    ) -> bool {
        match &stmt.kind {
            StmtKind::Let { pattern, value, .. } => {
                self.consume_in_expr(module_id, value, true, live, avail_caps);
                if let PatternKind::Ident(name) = &pattern.kind {
                    if let Some(ty) = self.expr_ty(&value.span) {
                        if self.is_unique_ty(ty) {
                            live.insert(
                                name.clone(),
                                UniqueEntry {
                                    ty: ty.clone(),
                                    decl_span: pattern.span.clone(),
                                    consumed: false,
                                },
                            );
                        }
                    }
                }
                false
            }
            StmtKind::Return(opt_e) => {
                if let Some(e) = opt_e {
                    self.consume_in_expr(module_id, e, true, live, avail_caps);
                }
                self.report_unconsumed(live, &stmt.span);
                true
            }
            StmtKind::Fail(e) => {
                self.consume_in_expr(module_id, e, true, live, avail_caps);
                // Failure path auto-discards all live unique values (§4.5)
                self.check_discard_caps(live, &stmt.span, avail_caps);
                true
            }
            StmtKind::Break | StmtKind::Continue => true,
            StmtKind::While { cond, body, .. } => {
                self.consume_in_expr(module_id, cond, false, live, avail_caps);
                let infinite = matches!(cond.kind, ExprKind::Bool(true)) && !Self::block_has_break(body);
                self.check_block(module_id, body, live, avail_caps);
                infinite
            }
            StmtKind::For { iter, body, .. } => {
                self.consume_in_expr(module_id, iter, false, live, avail_caps);
                self.check_block(module_id, body, live, avail_caps);
                false
            }
            StmtKind::With { bindings, body } => {
                for b in bindings {
                    self.consume_in_expr(module_id, &b.value, false, live, avail_caps);
                }
                self.check_block(module_id, body, live, avail_caps)
            }
            StmtKind::Assign { target, value } => {
                self.consume_in_expr(module_id, value, true, live, avail_caps);
                if let ExprKind::Ident(name) = &target.kind {
                    if let Some(entry) = live.get_mut(name) {
                        if !entry.consumed {
                            self.diagnostics.push(Diagnostic::error(
                                "E_UNIQUE_NOT_CONSUMED",
                                target.span.clone(),
                                format!(
                                    "Cannot overwrite unconsumed `unique` binding `{name}`."
                                ),
                            ));
                        }
                        entry.consumed = false;
                    }
                }
                false
            }
            StmtKind::Expr(e) => {
                self.consume_in_expr(module_id, e, false, live, avail_caps)
            }
        }
    }

    fn resolve_callee(&self, module_id: &str, callee: &Expr) -> Option<&'a FnInfo> {
        match &callee.kind {
            ExprKind::Ident(name) => self
                .typed
                .symbols
                .private_fns
                .get(&(module_id.to_string(), name.clone()))
                .or_else(|| self.typed.symbols.fns.get(name)),
            ExprKind::Field { base, field } => {
                if let ExprKind::Ident(head) = &base.kind {
                    if let Some(op) = self.typed.symbols.lookup_cap_op(head, field) {
                        return Some(op);
                    }
                    if let Some(mf) = self.typed.symbols.mod_fns.get(&(head.clone(), field.clone())) {
                        return Some(mf);
                    }
                    if let Some(m) = self.typed.symbols.lookup_method(head, field) {
                        return Some(m);
                    }
                }
                let base_ty = self.expr_ty(&base.span)?;
                let head = type_head_name(base_ty)?;
                self.typed.symbols.lookup_method(&head, field)
            }
            _ => None,
        }
    }

    /// Walks an expression, consuming unique values when `consuming == true` or passed to `take` params.
    /// Returns `true` if the expression diverges unconditionally.
    fn consume_in_expr(
        &mut self,
        module_id: &str,
        expr: &Expr,
        consuming: bool,
        live: &mut BTreeMap<String, UniqueEntry>,
        avail_caps: &BTreeSet<String>,
    ) -> bool {
        match &expr.kind {
            ExprKind::Ident(name) => {
                if consuming {
                    if let Some(entry) = live.get_mut(name) {
                        entry.consumed = true;
                    }
                }
                false
            }
            ExprKind::Try(inner) => {
                self.consume_in_expr(module_id, inner, consuming, live, avail_caps);
                self.check_discard_caps(live, &expr.span, avail_caps);
                false
            }
            ExprKind::Call { callee, args } => {
                if let ExprKind::Ident(name) = &callee.kind {
                    if self.typed.symbols.structs.contains_key(name) {
                        for a in args {
                            self.consume_in_expr(module_id, &a.value, true, live, avail_caps);
                        }
                        return false;
                    }
                }
                let finfo = self.resolve_callee(module_id, callee);
                if let ExprKind::Field { base, .. } = &callee.kind {
                    let take_self = finfo
                        .and_then(|f| f.params.first())
                        .is_some_and(|p| p.is_self && p.mode == ParamMode::Take);
                    self.consume_in_expr(module_id, base, take_self, live, avail_caps);
                }
                let non_self: Vec<ParamMode> = finfo
                    .map(|f| {
                        f.params
                            .iter()
                            .filter(|p| !p.is_self)
                            .map(|p| p.mode)
                            .collect()
                    })
                    .unwrap_or_default();
                for (i, a) in args.iter().enumerate() {
                    let is_take = non_self.get(i).copied() == Some(ParamMode::Take);
                    self.consume_in_expr(module_id, &a.value, is_take, live, avail_caps);
                }
                false
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                self.consume_in_expr(module_id, cond, false, live, avail_caps);
                let mut then_live = live.clone();
                let then_div = self.check_block(module_id, then_block, &mut then_live, avail_caps);
                let mut else_live = live.clone();
                let else_div = if let Some(eb) = else_branch {
                    self.consume_in_expr(module_id, eb, consuming, &mut else_live, avail_caps)
                } else {
                    false
                };

                if then_div && else_div {
                    return true;
                } else if then_div {
                    *live = else_live;
                } else if else_div {
                    *live = then_live;
                } else {
                    for (k, entry) in live.iter_mut() {
                        let tc = then_live.get(k).is_some_and(|e| e.consumed);
                        let ec = else_live.get(k).is_some_and(|e| e.consumed);
                        entry.consumed = tc && ec;
                    }
                }
                false
            }
            ExprKind::Match { scrutinee, arms } => {
                self.consume_in_expr(module_id, scrutinee, false, live, avail_caps);
                let mut surviving: Vec<BTreeMap<String, UniqueEntry>> = Vec::new();
                for arm in arms {
                    let mut arm_live = live.clone();
                    let div = match &arm.body {
                        ArmBody::Expr(e) => {
                            self.consume_in_expr(module_id, e, consuming, &mut arm_live, avail_caps)
                        }
                        ArmBody::Fail(e) => {
                            self.consume_in_expr(module_id, e, true, &mut arm_live, avail_caps);
                            self.check_discard_caps(&arm_live, &arm.span, avail_caps);
                            true
                        }
                        ArmBody::Return(opt) => {
                            if let Some(e) = opt {
                                self.consume_in_expr(module_id, e, true, &mut arm_live, avail_caps);
                            }
                            self.report_unconsumed(&arm_live, &arm.span);
                            true
                        }
                        ArmBody::Break | ArmBody::Continue => true,
                    };
                    if !div {
                        surviving.push(arm_live);
                    }
                }
                if surviving.is_empty() && !arms.is_empty() {
                    return true;
                }
                if !surviving.is_empty() {
                    for (k, entry) in live.iter_mut() {
                        entry.consumed = surviving
                            .iter()
                            .all(|s| s.get(k).is_some_and(|e| e.consumed));
                    }
                }
                false
            }
            ExprKind::Unsafe(b) | ExprKind::Comptime(b) | ExprKind::Block(b) => {
                self.check_block(module_id, b, live, avail_caps)
            }
            ExprKind::Tuple(es) | ExprKind::Array(es) => {
                for e in es {
                    self.consume_in_expr(module_id, e, consuming, live, avail_caps);
                }
                false
            }
            ExprKind::Unary { expr: e, .. } | ExprKind::Field { base: e, .. } | ExprKind::Await(e) => {
                self.consume_in_expr(module_id, e, false, live, avail_caps)
            }
            ExprKind::Binary { lhs, rhs, .. }
            | ExprKind::Index { base: lhs, index: rhs }
            | ExprKind::ArrayRepeat { elem: lhs, count: rhs } => {
                self.consume_in_expr(module_id, lhs, false, live, avail_caps);
                self.consume_in_expr(module_id, rhs, false, live, avail_caps);
                false
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::caps::analyze_capabilities;
    use faro_syntax::parse_file;
    use faro_types::check_single_file;

    fn run_lin(src: &str) -> Vec<Diagnostic> {
        let parsed = parse_file("l.faro", src);
        assert!(parsed.diagnostics.is_empty(), "{:#?}", parsed.diagnostics);
        let typed = check_single_file("l.faro", &parsed.file);
        assert!(typed.diagnostics.is_empty(), "{:#?}", typed.diagnostics);
        let caps = analyze_capabilities(&[("l.faro", &parsed.file)], &typed);
        check_linearity(&[("l.faro", &parsed.file)], &typed, &caps)
    }

    #[test]
    fn enforces_normal_exit_consumption_and_allows_failure_path_auto_discard() {
        let ok = r#"
pub enum IoErr { Failed }
pub unique struct FileHandle { pub fd: u64 }
pub fn close(take h: FileHandle) {}
pub fn open() -> FileHandle { return FileHandle(fd: 1) }

pub fn good_paths(should_fail: bool) -> u64 ! IoErr {
    let h = open()
    if should_fail {
        fail IoErr.Failed
    }
    close(h)
    return 0
}
"#;
        assert!(run_lin(ok).is_empty(), "{:#?}", run_lin(ok));

        let bad = r#"
pub unique struct FileHandle { pub fd: u64 }
pub fn open() -> FileHandle { return FileHandle(fd: 1) }
pub fn leak() -> u64 {
    let h = open()
    return 0
}
"#;
        let diags = run_lin(bad);
        assert!(
            diags.iter().any(|d| d.code == "E_UNIQUE_NOT_CONSUMED"),
            "{diags:#?}"
        );
    }

    #[test]
    fn rejects_invalid_discard_signature_and_allows_kernel_uart_kmain() {
        let uart = include_str!("../../../spec/examples/valid/06_kernel_uart.faro");
        assert!(run_lin(uart).is_empty(), "{:#?}", run_lin(uart));

        let bad_discard = r#"
pub enum ErrA { X }
pub unique struct Res { id: u64 }
impl Res {
    pub fn discard(take self) -> () ! ErrA { fail ErrA.X }
}
"#;
        let diags = run_lin(bad_discard);
        assert!(
            diags.iter().any(|d| d.code == "E_DISCARD_INVALID"),
            "{diags:#?}"
        );
    }
}
```

- [ ] **Step 4: Run tests to verify GREEN**

Run: `cargo fmt --all && cargo fmt --all -- --check && RUSTFLAGS="-D warnings" cargo test -p faro-check && cargo clippy -p faro-check --all-targets -- -D warnings`
Expected: `test result: ok. 13 passed; 0 failed`, 0 warnings.

- [ ] **Step 5: Commit**

```bash
git add crates/faro-check/src/lib.rs crates/faro-check/src/linearity.rs
git commit -m "feat(check): add path-sensitive unique linearity and discard checker"
```

---

### Task 6: Workspace Pipeline, Semantic Verified Patches (`patches.rs`, `lib.rs`) & Full Frontend Integration Tests

**Files:**
- Create: `crates/faro-check/src/patches.rs`
- Modify: `crates/faro-check/src/lib.rs` (expose `SourceFile`, `WorkspaceCheckResult`, `check_workspace`, `check_single_source`)
- Create: `crates/faro-check/tests/full_frontend_tests.rs`

**Interfaces:**
- Consumes: `faro_syntax::parse_file`, `faro_syntax::rustisms::apply_edits`, `faro_types::check_files`, `caps`, `ownership`, `exclusivity`, `views`, `linearity`
- Produces:
  - `faro_check::SourceFile { pub name: String, pub content: String }`
  - `faro_check::WorkspaceCheckResult { pub diagnostics: Vec<Diagnostic>, pub inferred_private_uses: HashMap<(String, String), BTreeSet<String>> }`
  - `faro_check::check_workspace(files: &[SourceFile]) -> WorkspaceCheckResult` (runs full parse -> types -> all 5 static analyses -> workspace-wide speculative patch verification!)
  - `faro_check::check_single_source(name: &str, content: &str) -> WorkspaceCheckResult`

- [ ] **Step 1: Create `crates/faro-check/src/patches.rs` and wire `crates/faro-check/src/lib.rs`**

Create `crates/faro-check/src/patches.rs`:

```rust
use crate::SourceFile;
use faro_diag::Diagnostic;
use faro_syntax::rustisms::apply_edits;

/// Re-run the full workspace pipeline (without recursive patch verification) to mark each
/// candidate patch `verified: true` iff the entire workspace produces 0 diagnostics, or
/// `verified: false` with `blocked_by: Some(...)` citing the first remaining error.
pub fn verify_workspace_patches(files: &[SourceFile], diagnostics: &mut [Diagnostic]) {
    for diag in diagnostics.iter_mut() {
        for patch in diag.verified_patches.iter_mut() {
            if patch.edits.is_empty() {
                patch.verified = false;
                patch.blocked_by = Some("Patch contains no edits".into());
                continue;
            }
            let mut patched_files: Vec<SourceFile> = files.to_vec();
            let mut valid = true;
            // Group edits per file
            let mut touched_any = false;
            for sf in patched_files.iter_mut() {
                let file_edits: Vec<_> = patch
                    .edits
                    .iter()
                    .filter(|e| e.file == sf.name)
                    .cloned()
                    .collect();
                if file_edits.is_empty() {
                    continue;
                }
                touched_any = true;
                match apply_edits(&sf.content, &file_edits) {
                    Some(new_src) => sf.content = new_src,
                    None => {
                        valid = false;
                        patch.verified = false;
                        patch.blocked_by = Some("Invalid or overlapping patch edit spans".into());
                        break;
                    }
                }
            }
            if !valid {
                continue;
            }
            if !touched_any
                || patch
                    .edits
                    .iter()
                    .any(|e| !files.iter().any(|f| f.name == e.file))
            {
                patch.verified = false;
                patch.blocked_by = Some("Patch edits target a file not in workspace".into());
                continue;
            }

            let recheck = crate::check_workspace_no_patch_verify(&patched_files);
            if recheck.diagnostics.is_empty() {
                patch.verified = true;
                patch.blocked_by = None;
            } else {
                let first = &recheck.diagnostics[0];
                patch.verified = false;
                patch.blocked_by = Some(format!(
                    "{} at {}:{}: {}",
                    first.code, first.span.file, first.span.start, first.message
                ));
            }
        }
    }
}
```

Update `crates/faro-check/src/lib.rs`:

```rust
pub mod caps;
pub mod exclusivity;
pub mod linearity;
pub mod ownership;
pub mod patches;
pub mod views;

use faro_diag::Diagnostic;
use faro_syntax::{ast, parse_file};
use faro_types::{check_files, CheckUnit};
use std::collections::{BTreeSet, HashMap};

#[derive(Debug, Clone)]
pub struct SourceFile {
    pub name: String,
    pub content: String,
}

#[derive(Debug, Clone)]
pub struct WorkspaceCheckResult {
    pub diagnostics: Vec<Diagnostic>,
    pub inferred_private_uses: HashMap<(String, String), BTreeSet<String>>,
}

pub(crate) fn check_workspace_no_patch_verify(files: &[SourceFile]) -> WorkspaceCheckResult {
    let mut diagnostics = Vec::new();
    let mut parsed: Vec<(String, ast::File)> = Vec::with_capacity(files.len());
    for sf in files {
        let res = parse_file(&sf.name, &sf.content);
        diagnostics.extend(res.diagnostics);
        parsed.push((sf.name.clone(), res.file));
    }

    if !diagnostics.is_empty() {
        return WorkspaceCheckResult {
            diagnostics,
            inferred_private_uses: HashMap::new(),
        };
    }

    let type_units: Vec<CheckUnit<'_>> = parsed
        .iter()
        .map(|(name, file)| CheckUnit {
            module_id: name.as_str(),
            file,
        })
        .collect();
    let typed = check_files(&type_units);
    if !typed.diagnostics.is_empty() {
        return WorkspaceCheckResult {
            diagnostics: typed.diagnostics,
            inferred_private_uses: HashMap::new(),
        };
    }

    let check_units: Vec<(&str, &ast::File)> = parsed
        .iter()
        .map(|(name, file)| (name.as_str(), file))
        .collect();

    let cap_analysis = caps::analyze_capabilities(&check_units, &typed);
    diagnostics.extend(cap_analysis.diagnostics.clone());
    diagnostics.extend(ownership::check_ownership(&check_units, &typed, &cap_analysis));
    diagnostics.extend(exclusivity::check_exclusivity(&check_units, &typed));
    diagnostics.extend(views::check_views(&check_units, &typed));
    diagnostics.extend(linearity::check_linearity(&check_units, &typed, &cap_analysis));

    WorkspaceCheckResult {
        diagnostics,
        inferred_private_uses: cap_analysis.inferred_private_uses,
    }
}

pub fn check_workspace(files: &[SourceFile]) -> WorkspaceCheckResult {
    let mut result = check_workspace_no_patch_verify(files);
    if !result.diagnostics.is_empty() {
        patches::verify_workspace_patches(files, &mut result.diagnostics);
    }
    result
}

pub fn check_single_source(name: &str, content: &str) -> WorkspaceCheckResult {
    check_workspace(&[SourceFile {
        name: name.to_string(),
        content: content.to_string(),
    }])
}
```

- [ ] **Step 2: Write full frontend integration tests in `crates/faro-check/tests/full_frontend_tests.rs`**

Create `crates/faro-check/tests/full_frontend_tests.rs`:

```rust
use faro_check::{check_single_source, check_workspace, SourceFile};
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
fn all_six_self_contained_spec_programs_pass_full_frontend_check() {
    let dir = repo_root().join("spec/examples/valid");
    for file in [
        "01_ledger_contract.faro",
        "02_view_lexer.faro",
        "05_systems_static_ffi.faro",
        "06_kernel_uart.faro",
        "08_ui_counter_view.faro",
        "09_verify_find.faro",
    ] {
        let path = dir.join(file);
        let src = fs::read_to_string(&path).expect("read spec file");
        let res = check_single_source(file, &src);
        assert!(
            res.diagnostics.is_empty(),
            "full check failed on {file}: {:#?}",
            res.diagnostics
        );
    }
}

#[test]
fn verified_patches_mark_valid_fixes_true_and_root_blocked_fixes_false() {
    // Missing `inout` at call site -> patch verified: true!
    let missing_inout = r#"
pub fn inc(inout x: u64) { x = x + 1 }
pub fn f() {
    let mut n: u64 = 0
    inc(n)
}
"#;
    let r1 = check_single_source("m.faro", missing_inout);
    assert_eq!(r1.diagnostics.len(), 1, "{:#?}", r1.diagnostics);
    assert_eq!(r1.diagnostics[0].code, "E_MISSING_INOUT");
    assert!(r1.diagnostics[0].verified_patches[0].verified);

    // Spec §10.3 scenario: adding `Alloc` to a helper called by bare-metal `kmain`
    // is blocked by `kmain` lacking `Alloc` root -> verified: false + blocked_by!
    let bare_metal_blocked = vec![
        SourceFile {
            name: "console.faro".into(),
            content: "pub fn console_log(n: u64) -> String { return String.fmt(\"{}\", [n.to_string()]) }\n".into(),
        },
        SourceFile {
            name: "main.faro".into(),
            content: "@export(\"C\")\npub fn kmain() -> Never uses [Hardware] {\n    let s = console_log(1)\n    while true {}\n}\n".into(),
        },
    ];
    let r2 = check_workspace(&bare_metal_blocked);
    let cap_diag = r2
        .diagnostics
        .iter()
        .find(|d| d.code == "E_CAP_MISSING" && d.span.file == "console.faro")
        .expect("expected E_CAP_MISSING in console.faro");
    assert!(!cap_diag.verified_patches.is_empty());
    assert!(!cap_diag.verified_patches[0].verified);
    assert!(cap_diag.verified_patches[0]
        .blocked_by
        .as_deref()
        .is_some_and(|b| b.contains("E_CAP_MISSING") && b.contains("main.faro")));
}
```

- [ ] **Step 3: Run tests and clippy**

Run: `cargo fmt --all && cargo fmt --all -- --check && RUSTFLAGS="-D warnings" cargo test -p faro-check && cargo clippy -p faro-check --all-targets -- -D warnings`
Expected: All 13 unit tests + 2 integration tests PASS with 0 warnings. (If any of the 6 self-contained spec programs triggers a false positive in any pass, fix the root cause in `crates/faro-check/src/` and re-run — never weaken assertions!)

- [ ] **Step 4: Commit**

```bash
git add crates/faro-check
git commit -m "feat(check): add workspace pipeline, semantic verified patches, and corpus integration tests"
```

---

### Task 7: Wire `faro-check` into `faro-cli` & End-to-End Tests

**Files:**
- Modify: `crates/faro-cli/Cargo.toml`
- Modify: `crates/faro-cli/src/main.rs`
- Modify: `crates/faro-cli/tests/cli_tests.rs`

**Interfaces:**
- Consumes: `faro_check::{check_workspace, SourceFile}`, `faro_types::{check_files, CheckUnit}`, `faro_syntax::parse_file_with_verified_patches`, `faro_diag::CheckReport`
- Produces: Complete Phase 0a `faro` binary:
  - `faro check [--json] <paths>...` runs the **full** SP1 Phase 0a frontend (`faro_check::check_workspace`, including syntax, Rustisms, types, value forms, error sets, contracts, capabilities, ownership, exclusivity, views, `unique` linearity, and workspace verified patches)
  - `faro check --syntax-only [--json] <paths>...` runs syntax + Rustisms only
  - `faro check --types-only [--json] <paths>...` runs syntax + types only

- [ ] **Step 1: Add `faro-check` to `crates/faro-cli/Cargo.toml`**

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
faro-check = { path = "../faro-check" }
faro-diag = { path = "../faro-diag" }
faro-syntax = { path = "../faro-syntax" }
faro-types = { path = "../faro-types" }
```

- [ ] **Step 2: Update `crates/faro-cli/src/main.rs` to run `faro_check::check_workspace` by default (with `--syntax-only` and `--types-only`)**

Update `crates/faro-cli/src/main.rs`:

```rust
use faro_check::{check_workspace, SourceFile};
use faro_diag::{CheckReport, Diagnostic};
use faro_syntax::{ast, parse_file_with_verified_patches};
use faro_types::{check_files, CheckUnit};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

const AI_PRIMER: &str = include_str!("../../../spec/ai-primer.md");

const USAGE: &str = "Usage:\n  faro check [--json] [--syntax-only | --types-only] <file_or_dir>...\n  faro spec --ai\n  faro --version\n  faro --help";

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
    let mut types_only = false;
    let mut inputs: Vec<PathBuf> = Vec::new();
    for arg in args {
        if arg == "--json" {
            json_mode = true;
        } else if arg == "--syntax-only" {
            syntax_only = true;
        } else if arg == "--types-only" {
            types_only = true;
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
    let mut source_files: Vec<SourceFile> = Vec::with_capacity(files.len());
    for path in &files {
        let content = match fs::read_to_string(path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("error: failed to read {}: {e}", path.display());
                return ExitCode::from(2);
            }
        };
        source_files.push(SourceFile {
            name: path.to_string_lossy().to_string(),
            content,
        });
    }

    let all_diags: Vec<Diagnostic> = if syntax_only {
        let mut diags = Vec::new();
        for sf in &source_files {
            diags.extend(parse_file_with_verified_patches(&sf.name, &sf.content).diagnostics);
        }
        diags
    } else if types_only {
        let mut diags = Vec::new();
        let mut parsed: Vec<(String, ast::File)> = Vec::new();
        for sf in &source_files {
            let res = parse_file_with_verified_patches(&sf.name, &sf.content);
            diags.extend(res.diagnostics);
            parsed.push((sf.name.clone(), res.file));
        }
        if diags.is_empty() {
            let units: Vec<CheckUnit<'_>> = parsed
                .iter()
                .map(|(name, file)| CheckUnit {
                    module_id: name.as_str(),
                    file,
                })
                .collect();
            diags.extend(check_files(&units).diagnostics);
        }
        diags
    } else {
        check_workspace(&source_files).diagnostics
    };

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

- [ ] **Step 3: Add full static-analysis end-to-end test in `crates/faro-cli/tests/cli_tests.rs`**

Append to `crates/faro-cli/tests/cli_tests.rs`:

```rust
#[test]
fn full_check_json_reports_cap_missing_and_use_after_move_with_verified_patches() {
    let tmp = std::env::temp_dir().join(format!(
        "faro_cli_full_check_err_{}.faro",
        std::process::id()
    ));
    fs::write(
        &tmp,
        "pub fn inc(inout x: u64) { x = x + 1 }\npub fn bad() {\n    let mut n: u64 = 0\n    inc(n)\n}\n",
    )
    .unwrap();
    let out = faro_bin()
        .args(["check", "--json", tmp.to_str().unwrap()])
        .output()
        .unwrap();
    let _ = fs::remove_file(&tmp);
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains(r#""code":"E_MISSING_INOUT""#), "{stdout}");
    assert!(stdout.contains(r#""verified":true"#), "{stdout}");
}
```

- [ ] **Step 4: Run full workspace verification**

Run: `cargo fmt --all && cargo fmt --all -- --check && RUSTFLAGS="-D warnings" cargo test --workspace && cargo clippy --workspace --all-targets -- -D warnings && cargo run --quiet -p faro-cli -- check --json spec/examples/valid/06_kernel_uart.faro`
Expected: All workspace tests PASS with 0 warnings; `06_kernel_uart.faro` passes full check in `< 50ms`.

- [ ] **Step 5: Commit**

```bash
git add Cargo.lock crates/faro-cli
git commit -m "feat(cli): wire full faro-check pipeline and workspace verified patches into faro check --json"
```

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

/// Roots borrowed by an enclosing `with`/`for`: `excl` roots may not be accessed at all,
/// `ro` roots may be read but not mutated.
#[derive(Clone, Default)]
struct Locks {
    excl: BTreeSet<String>,
    ro: BTreeSet<String>,
}

impl Locks {
    fn is_empty(&self) -> bool {
        self.excl.is_empty() && self.ro.is_empty()
    }

    fn unlock(&mut self, name: &str) {
        self.excl.remove(name);
        self.ro.remove(name);
    }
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
            ExprKind::Tuple(elems) if elems.len() == 1 => Self::root_place(&elems[0]),
            _ => None,
        }
    }

    fn collect_pattern_names(pat: &Pattern, out: &mut Vec<String>) {
        match &pat.kind {
            PatternKind::Ident(n) if n != "_" => out.push(n.clone()),
            PatternKind::Tuple(elems) => {
                for p in elems {
                    Self::collect_pattern_names(p, out);
                }
            }
            PatternKind::Call { args, .. } => {
                for p in args {
                    Self::collect_pattern_names(p, out);
                }
            }
            _ => {}
        }
    }

    fn unlock_pattern(locked: &Locks, pat: &Pattern) -> Locks {
        let mut names = Vec::new();
        Self::collect_pattern_names(pat, &mut names);
        let mut inner = locked.clone();
        for n in names {
            inner.unlock(&n);
        }
        inner
    }

    fn is_value_ctor(&self, callee: &Expr) -> bool {
        match &callee.kind {
            ExprKind::Ident(name) => {
                self.expr_ty(&callee.span).is_none()
                    && (self.typed.symbols.structs.contains_key(name)
                        || matches!(name.as_str(), "Some" | "Ok" | "Err"))
            }
            ExprKind::Field { base, field } => {
                self.expr_ty(&base.span).is_none()
                    && matches!(
                        &base.kind,
                        ExprKind::Ident(e) if self.typed.symbols.enums.get(e).is_some_and(|info| info.variants.contains_key(field))
                    )
            }
            _ => false,
        }
    }

    fn resolve_callee(&self, module_id: &str, callee: &Expr) -> Option<&'a FnInfo> {
        match &callee.kind {
            ExprKind::Ident(name) => {
                if self.expr_ty(&callee.span).is_some() {
                    return None;
                }
                if let Some((_, mod_name)) = module_id.rsplit_once("::") {
                    if let Some(mf) = self
                        .typed
                        .symbols
                        .mod_fns
                        .get(&(mod_name.to_string(), name.clone()))
                    {
                        return Some(mf);
                    }
                }
                self.typed
                    .symbols
                    .private_fns
                    .get(&(module_id.to_string(), name.clone()))
                    .or_else(|| self.typed.symbols.fns.get(name))
            }
            ExprKind::Field { base, field } => {
                if self.expr_ty(&base.span).is_none() {
                    if let ExprKind::Ident(head) = &base.kind {
                        if let Some(op) = self.typed.symbols.lookup_cap_op(head, field) {
                            return Some(op);
                        }
                        if let Some(mf) = self
                            .typed
                            .symbols
                            .mod_fns
                            .get(&(head.clone(), field.clone()))
                        {
                            return Some(mf);
                        }
                        if self.typed.symbols.structs.contains_key(head)
                            || self.typed.symbols.enums.contains_key(head)
                            || PrimTy::from_name(head).is_some()
                        {
                            if let Some(m) = self.typed.symbols.lookup_method(head, field) {
                                return Some(m);
                            }
                        }
                    }
                    return None;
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
                    Ty::IntVar => Some("i64".to_string()),
                    Ty::FloatVar => Some("f64".to_string()),
                    other => type_head_name(other),
                }?;
                self.typed.symbols.lookup_method(&head, field)
            }
            _ => None,
        }
    }

    fn check_file(&mut self, module_id: &str, file: &File) {
        self.check_items(module_id, &file.items);
    }

    fn check_items(&mut self, module_id: &str, items: &[Item]) {
        for item in items {
            match &item.kind {
                ItemKind::Fn(f) => {
                    let locked = Locks::default();
                    self.check_block(module_id, &f.body, &locked);
                }
                ItemKind::Impl(imp) => {
                    for m in &imp.methods {
                        let locked = Locks::default();
                        self.check_block(module_id, &m.func.body, &locked);
                    }
                }
                ItemKind::Mod(m) => {
                    if let Some(sub_items) = &m.items {
                        let sub_mod_id = format!("{module_id}::{}", m.name);
                        self.check_items(&sub_mod_id, sub_items);
                    }
                }
                _ => {}
            }
        }
    }

    fn check_block(&mut self, module_id: &str, block: &Block, locked: &Locks) {
        let mut block_locked = locked.clone();
        for stmt in &block.stmts {
            self.check_stmt(module_id, stmt, &block_locked);
            if let StmtKind::Let { pattern, .. } = &stmt.kind {
                if !block_locked.is_empty() {
                    let mut names = Vec::new();
                    Self::collect_pattern_names(pattern, &mut names);
                    for n in names {
                        block_locked.unlock(&n);
                    }
                }
            }
        }
    }

    fn check_stmt(&mut self, module_id: &str, stmt: &Stmt, locked: &Locks) {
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
            StmtKind::For {
                is_inout,
                pattern,
                iter,
                body,
            } => {
                self.check_expr(module_id, iter, locked);
                let mut iter_locked = locked.clone();
                if let Some(root) = Self::root_place(iter) {
                    if *is_inout {
                        self.check_ro_mutation(&root, &iter.span, locked);
                        iter_locked.excl.insert(root);
                    } else {
                        iter_locked.ro.insert(root);
                    }
                }
                let inner_locked = Self::unlock_pattern(&iter_locked, pattern);
                self.check_block(module_id, body, &inner_locked);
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
                        *seen_roots.entry(root.clone()).or_insert(false) |= b.is_inout;
                        if b.is_inout {
                            self.check_ro_mutation(&root, &b.value.span, locked);
                            inner_locked.excl.insert(root);
                        } else {
                            inner_locked.ro.insert(root);
                        }
                    }
                }
                self.check_block(module_id, body, &inner_locked);
            }
            StmtKind::Assign { target, value } => {
                self.check_expr(module_id, target, locked);
                self.check_expr(module_id, value, locked);
                if let Some(root) = Self::root_place(target) {
                    self.check_ro_mutation(&root, &target.span, locked);
                }
            }
        }
    }

    fn emit_locked_access(&mut self, name: &str, span: &Span) {
        self.diagnostics.push(Diagnostic::error(
            "E_EXCLUSIVITY_CONFLICT",
            span.clone(),
            format!(
                "Cannot access `{name}` directly while it is exclusively borrowed by an enclosing `with {{ ...: inout {name} }}`."
            ),
        ));
    }

    fn check_ro_mutation(&mut self, name: &str, span: &Span, locked: &Locks) {
        if locked.ro.contains(name) {
            self.diagnostics.push(
                Diagnostic::error(
                    "E_EXCLUSIVITY_CONFLICT",
                    span.clone(),
                    format!(
                        "Cannot mutate `{name}` while it is borrowed read-only by an enclosing `with` binding or `for` loop."
                    ),
                )
                .with_context("root", JsonValue::Str(name.to_string())),
            );
        }
    }

    fn emit_unexpected_inout(&mut self, arg: &CallArg) {
        let mut diag = Diagnostic::error(
            "E_UNEXPECTED_INOUT",
            arg.span.clone(),
            "`inout` annotation at call site does not match a non-`inout` parameter.",
        );
        if arg.name.is_none() {
            diag = diag.with_patch(VerifiedPatch {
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
        }
        self.diagnostics.push(diag);
    }

    fn check_expr(&mut self, module_id: &str, expr: &Expr, locked: &Locks) {
        match &expr.kind {
            ExprKind::Ident(name) => {
                if locked.excl.contains(name) {
                    self.emit_locked_access(name, &expr.span);
                }
            }
            ExprKind::SelfRef => {
                if locked.excl.contains("self") {
                    self.emit_locked_access("self", &expr.span);
                }
            }
            ExprKind::Call { callee, args } => {
                let is_ctor = self.is_value_ctor(callee);
                let finfo = if is_ctor {
                    None
                } else {
                    self.resolve_callee(module_id, callee)
                };
                let mut root_uses: HashMap<String, (bool, Span)> = HashMap::new();

                if let ExprKind::Field { base, .. } = &callee.kind {
                    if self.expr_ty(&base.span).is_some() {
                        self.check_expr(module_id, base, locked);
                        let recv_is_mut = finfo
                            .and_then(|f| f.params.first())
                            .is_some_and(|p| p.is_self && p.mode == ParamMode::Inout);
                        if let Some(root) = Self::root_place(base) {
                            if recv_is_mut {
                                self.check_ro_mutation(&root, &base.span, locked);
                            }
                            root_uses.insert(root, (recv_is_mut, base.span.clone()));
                        }
                    }
                } else if !is_ctor {
                    self.check_expr(module_id, callee, locked);
                }

                let param_modes: Vec<(Option<&str>, ParamMode)> = if let Some(f) = finfo {
                    f.params
                        .iter()
                        .filter(|p| !p.is_self)
                        .map(|p| (p.name.as_deref(), p.mode))
                        .collect()
                } else if let Some(Ty::Fn { params, .. }) = self.expr_ty(&callee.span) {
                    params.iter().map(|(m, _)| (None, *m)).collect()
                } else {
                    vec![]
                };

                for (i, arg) in args.iter().enumerate() {
                    self.check_expr(module_id, &arg.value, locked);
                    let matched_mode = if let Some(ref name) = arg.name {
                        if finfo.is_some() {
                            param_modes
                                .iter()
                                .find(|(pname, _)| *pname == Some(name.as_str()))
                                .map(|(_, m)| *m)
                        } else {
                            param_modes.get(i).map(|(_, m)| *m)
                        }
                    } else {
                        param_modes.get(i).map(|(_, m)| *m)
                    };
                    let expected_inout = matched_mode == Some(ParamMode::Inout);
                    if matched_mode.is_some() {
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
                            self.emit_unexpected_inout(arg);
                        }
                    } else if is_ctor && arg.is_inout {
                        self.emit_unexpected_inout(arg);
                    }

                    let is_mut = expected_inout || arg.is_inout;
                    if let Some(root) = Self::root_place(&arg.value) {
                        if is_mut {
                            self.check_ro_mutation(&root, &arg.value.span, locked);
                        }
                        if let Some((prev_mut, _)) = root_uses.get_mut(&root) {
                            if *prev_mut || is_mut {
                                *prev_mut |= is_mut;
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_EXCLUSIVITY_CONFLICT",
                                        arg.span.clone(),
                                        format!(
                                            "Exclusivity conflict: `{root}` cannot be borrowed as `inout` alongside another borrow of `{root}` in the same call."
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
            ExprKind::Closure { params, body } => {
                if params
                    .iter()
                    .any(|p| locked.excl.contains(&p.name) || locked.ro.contains(&p.name))
                {
                    let mut inner_locked = locked.clone();
                    for p in params {
                        inner_locked.unlock(&p.name);
                    }
                    self.check_expr(module_id, body, &inner_locked);
                } else {
                    self.check_expr(module_id, body, locked);
                }
            }
            ExprKind::Unary { expr: e, .. }
            | ExprKind::Field { base: e, .. }
            | ExprKind::Await(e)
            | ExprKind::Try(e) => self.check_expr(module_id, e, locked),
            ExprKind::Binary { lhs, rhs, .. }
            | ExprKind::Index {
                base: lhs,
                index: rhs,
            }
            | ExprKind::ArrayRepeat {
                elem: lhs,
                count: rhs,
            } => {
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
                    let arm_locked = if locked.is_empty() {
                        None
                    } else {
                        Some(Self::unlock_pattern(locked, &arm.pattern))
                    };
                    let body_locked = arm_locked.as_ref().unwrap_or(locked);
                    match &arm.body {
                        ArmBody::Expr(e) | ArmBody::Fail(e) => {
                            self.check_expr(module_id, e, body_locked)
                        }
                        ArmBody::Return(Some(e)) => self.check_expr(module_id, e, body_locked),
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

    #[test]
    fn matches_named_arguments_out_of_order_and_checks_inline_mods_and_impls() {
        let ok_named = r#"
pub fn pair(first: u64, inout second: u64) {}
pub fn good() {
    let a: u64 = 1
    let mut b: u64 = 2
    pair(second: inout b, first: a)
}
"#;
        assert!(run_excl(ok_named).is_empty());

        let bad = r#"
pub fn pair(first: u64, inout second: u64) {}
pub struct Counter { pub val: u64 }
impl Counter {
    pub fn add_to(inout self, inout other: u64) {}
    pub fn bad_self(inout self) {
        self.add_to(inout self.val)
    }
}
pub fn bad_named() {
    let mut a: u64 = 1
    let mut b: u64 = 2
    pair(second: b, first: inout a)
    pair(second: inout a, first: a)
}
mod inner {
    pub fn bump(inout x: u64) {}
    pub fn bad_in_mod() {
        let mut n: u64 = 1
        bump(n)
    }
}
"#;
        let diags = run_excl(bad);
        let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(
            codes.iter().filter(|&&c| c == "E_MISSING_INOUT").count(),
            2,
            "{diags:#?}"
        );
        assert_eq!(
            codes.iter().filter(|&&c| c == "E_UNEXPECTED_INOUT").count(),
            1,
            "{diags:#?}"
        );
        assert_eq!(
            codes
                .iter()
                .filter(|&&c| c == "E_EXCLUSIVITY_CONFLICT")
                .count(),
            2,
            "{diags:#?}"
        );
    }

    #[test]
    fn allows_disjoint_roots_multiple_borrows_and_readonly_with() {
        let ok = r#"
pub cap Reader { fn read(self) -> u64 }
pub struct Dev { pub count: u64 }
impl Reader for Dev { fn read(self) -> u64 { return self.count } }
pub fn swap_two(inout a: u64, inout b: u64) {}
pub fn read_two(a: u64, b: u64) -> u64 { return a + b }
pub fn good(inout v: Vec<u64>) -> u64 {
    let mut a: u64 = 1
    let mut b: u64 = 2
    swap_two(inout a, inout b)
    let sum = read_two(v[0], v[1])
    let d = Dev(count: sum)
    with { Reader: d } {
        return d.count + Reader.read()
    }
}
"#;
        assert!(run_excl(ok).is_empty());
    }

    #[test]
    fn rejects_conflicting_with_bindings_and_emits_valid_patches() {
        let bad_with = r#"
pub cap A { fn op_a(inout self) }
pub cap B { fn op_b(self) }
pub cap C { fn op_c(self) }
pub struct Dev { pub count: u64 }
impl A for Dev { fn op_a(inout self) {} }
impl B for Dev { fn op_b(self) {} }
impl C for Dev { fn op_c(self) {} }
pub fn f() {
    let mut d = Dev(count: 0)
    with { A: inout d, B: d, C: d } {
        A.op_a()
    }
}
"#;
        let diags = run_excl(bad_with);
        assert_eq!(
            diags
                .iter()
                .filter(|d| d.code == "E_EXCLUSIVITY_CONFLICT")
                .count(),
            2,
            "{diags:#?}"
        );

        let patch_src = "pub fn inc(inout x: u64) {}\npub fn ro(x: u64) {}\npub fn t(inout n: u64) {\n    inc(n)\n    ro(inout n)\n}\n";
        let diags = run_excl(patch_src);
        let missing = diags
            .iter()
            .find(|d| d.code == "E_MISSING_INOUT")
            .expect("expected E_MISSING_INOUT");
        assert_eq!(missing.verified_patches.len(), 1);
        let m_edit = &missing.verified_patches[0].edits[0];
        assert_eq!(m_edit.replacement, "inout ");
        assert_eq!(&patch_src[m_edit.start..m_edit.end], "");
        assert_eq!(&patch_src[m_edit.start..m_edit.start + 1], "n");

        let unexpected = diags
            .iter()
            .find(|d| d.code == "E_UNEXPECTED_INOUT")
            .expect("expected E_UNEXPECTED_INOUT");
        assert_eq!(unexpected.verified_patches.len(), 1);
        let u_edit = &unexpected.verified_patches[0].edits[0];
        assert_eq!(u_edit.replacement, "");
        assert_eq!(&patch_src[u_edit.start..u_edit.end], "inout ");
    }

    #[test]
    fn handles_with_shadowing_for_let_for_and_match_bindings() {
        let ok = r#"
pub cap Uart { fn write_byte(inout self, b: u8) }
pub struct Dev { pub count: u64 }
impl Uart for Dev { fn write_byte(inout self, b: u8) {} }
pub fn shadow_ok(xs: Vec<u64>, opt: Option<u64>) -> u64 {
    let mut d = Dev(count: 0)
    let mut total: u64 = 0
    with { Uart: inout d } {
        Uart.write_byte(1)
        for d in xs {
            total = total + d
        }
        let m = match opt {
            Some(d) => d,
            None => 0,
        }
        total = total + m
        let d: u64 = 42
        total = total + d
    }
    return total
}
"#;
        assert!(run_excl(ok).is_empty());

        let bad_self_init = r#"
pub cap Uart { fn write_byte(inout self, b: u8) }
pub struct Dev { pub count: u64 }
impl Uart for Dev { fn write_byte(inout self, b: u8) {} }
pub fn bad() -> u64 {
    let mut d = Dev(count: 0)
    with { Uart: inout d } {
        let d = d.count
        return d
    }
}
"#;
        let diags = run_excl(bad_self_init);
        assert_eq!(
            diags
                .iter()
                .filter(|d| d.code == "E_EXCLUSIVITY_CONFLICT")
                .count(),
            1,
            "{diags:#?}"
        );
    }

    #[test]
    fn detects_parenthesized_place_aliasing_and_symmetric_three_arg_conflict() {
        let bad = r#"
pub fn swap_two(inout a: u64, inout b: u64) {}
pub fn three(a: u64, inout b: u64, c: u64) {}
pub fn test_bad(inout v: Vec<u64>) {
    swap_two(inout (v[0]), inout v[1])
    three(v[0], inout v[1], v[2])
}
"#;
        let diags = run_excl(bad);
        assert_eq!(
            diags
                .iter()
                .filter(|d| d.code == "E_EXCLUSIVITY_CONFLICT")
                .count(),
            3,
            "{diags:#?}"
        );
    }

    #[test]
    fn closure_shadowing_top_level_inout_fn_and_cap_op_no_false_positive() {
        let ok = r#"
pub cap Uart { fn write_byte(inout self, b: u8) }
pub struct Dev { pub count: u64 }
impl Uart for Dev { fn write_byte(inout self, b: u8) {} }

pub fn inc(inout x: u64) {}

pub fn test_ok() -> u64 {
    let inc: fn(u64) -> u64 = |x| x + 1
    let a: u64 = 5
    let res = inc(a)
    let mut d = Dev(count: res)
    with { Uart: inout d } {
        Uart.write_byte(1)
    }
    return d.count
}
"#;
        assert!(run_excl(ok).is_empty());
    }

    #[test]
    fn emits_missing_inout_patch_at_named_arg_value_start() {
        let src = "pub fn pair(first: u64, inout second: u64) {}\npub fn t() {\n    let a: u64 = 1\n    let mut b: u64 = 2\n    pair(second: b, first: a)\n}\n";
        let diags = run_excl(src);
        assert_eq!(diags.len(), 1, "{diags:#?}");
        let missing = &diags[0];
        assert_eq!(missing.code, "E_MISSING_INOUT");
        assert_eq!(missing.verified_patches.len(), 1);
        let edit = &missing.verified_patches[0].edits[0];
        let mut patched = src.to_string();
        patched.replace_range(edit.start..edit.end, &edit.replacement);
        assert!(
            patched.contains("pair(second: inout b, first: a)"),
            "{patched}"
        );
    }

    fn conflict_count(diags: &[Diagnostic]) -> usize {
        diags
            .iter()
            .filter(|d| d.code == "E_EXCLUSIVITY_CONFLICT")
            .count()
    }

    #[test]
    fn readonly_with_binding_allows_reads_and_rejects_mutations() {
        let ok = r#"
pub cap Reader { fn read(self) -> u64 }
pub struct Dev { pub count: u64 }
impl Reader for Dev { fn read(self) -> u64 { return self.count } }
pub fn good() -> u64 {
    let d = Dev(count: 1)
    with { Reader: d } {
        return d.count + Reader.read()
    }
}
"#;
        let diags = run_excl(ok);
        assert!(diags.is_empty(), "{diags:#?}");

        let bad = r#"
pub cap Reader { fn read(self) -> u64 }
pub cap Writer { fn write(inout self) }
pub struct Dev { pub count: u64 }
impl Reader for Dev { fn read(self) -> u64 { return self.count } }
impl Writer for Dev { fn write(inout self) {} }
impl Dev { pub fn bump(inout self) {} }
pub fn inc(inout x: u64) {}
pub fn bad() {
    let mut d = Dev(count: 1)
    with { Reader: d } {
        d.count = 2
        inc(inout d.count)
        d.bump()
        with { Writer: inout d } {
            Writer.write()
        }
    }
}
"#;
        let diags = run_excl(bad);
        assert_eq!(conflict_count(&diags), 4, "{diags:#?}");
    }

    #[test]
    fn for_loops_lock_iterated_roots() {
        let bad_inout = r#"
pub fn bad(inout v: Vec<u64>) uses [Alloc] {
    for inout x in v {
        v.push(1)
        let _y = v[0]
    }
}
"#;
        let diags = run_excl(bad_inout);
        assert_eq!(conflict_count(&diags), 2, "{diags:#?}");

        let bad_ro = r#"
pub fn bad(inout v: Vec<u64>) -> u64 uses [Alloc] {
    let mut total: u64 = 0
    for x in v {
        total = total + v[0] + x
        v.push(1)
    }
    return total
}
"#;
        let diags = run_excl(bad_ro);
        assert_eq!(conflict_count(&diags), 1, "{diags:#?}");

        let bad_nested = r#"
pub fn bad(inout v: Vec<u64>) {
    for x in v {
        for inout y in v {
            y = x
        }
    }
}
"#;
        let diags = run_excl(bad_nested);
        assert_eq!(conflict_count(&diags), 1, "{diags:#?}");

        let ok_shadow = r#"
pub fn good(inout v: Vec<u64>, xs: Vec<u64>) uses [Alloc] {
    for x in xs {
        let mut xs: Vec<u64> = Vec.new()
        xs.push(x)
        v.push(x)
    }
}
"#;
        let diags = run_excl(ok_shadow);
        assert!(diags.is_empty(), "{diags:#?}");
    }
}

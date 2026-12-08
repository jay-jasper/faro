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
                            self.inferred_private_uses
                                .insert(key.clone(), BTreeSet::new());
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

    fn record_cap(provided: &BTreeSet<String>, out: &mut BTreeSet<String>, cap: &str) {
        if cap == "Async" || !provided.contains(cap) {
            out.insert(cap.to_string());
        }
    }

    fn collect_expr_caps(
        &self,
        module_id: &str,
        expr: &Expr,
        provided: &BTreeSet<String>,
        out: &mut BTreeSet<String>,
    ) {
        match &expr.kind {
            ExprKind::Ident(name) => {
                if let Some(st) = self.symbols().statics.get(name) {
                    if st.is_mut {
                        Self::record_cap(provided, out, "RawMem");
                    } else if !classify_ty(&st.ty, self.symbols()).deeply_immutable {
                        Self::record_cap(provided, out, "Global");
                    }
                }
            }
            ExprKind::Call { callee, args } => {
                for a in args {
                    self.collect_expr_caps(module_id, &a.value, provided, out);
                }
                for cap in self.call_required_caps(module_id, callee, args) {
                    Self::record_cap(provided, out, &cap);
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
            | ExprKind::Index {
                base: lhs,
                index: rhs,
            }
            | ExprKind::ArrayRepeat {
                elem: lhs,
                count: rhs,
            } => {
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
            if imp.target_or_trait == cap_name
                && imp.for_type.as_deref() == Some(type_name.as_str())
            {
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
                    if let Some(mf) = self.symbols().mod_fns.get(&(head.clone(), field.clone())) {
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
                self.symbols()
                    .lookup_method(&head, field)
                    .map(|m| (m, false))
            }
            _ => None,
        }
    }

    fn call_required_caps(
        &self,
        module_id: &str,
        callee: &Expr,
        args: &[CallArg],
    ) -> BTreeSet<String> {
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
                                format!(
                                    "`static {}` cannot store `Shared<T>` or heap-allocated values.",
                                    s.name
                                ),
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
                        self.check_root_caps(
                            &f.sig.name,
                            &declared,
                            BARE_METAL_ROOT_CAPS,
                            &f.sig.span,
                        );
                    } else if item.is_pub && f.sig.name == "main" {
                        self.check_root_caps("main", &declared, HOSTED_MAIN_ROOT_CAPS, &f.sig.span);
                    }

                    self.fn_available_caps.insert(
                        (module_id.to_string(), f.sig.name.clone()),
                        declared.clone(),
                    );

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
                    let for_name = imp.for_type.as_ref().and_then(|t| match t {
                        TypeExpr::Named { path, .. } => Some(path.segments.join(".")),
                        _ => None,
                    });
                    let recv_name = for_name.unwrap_or_else(|| match &imp.target_or_trait {
                        TypeExpr::Named { path, .. } => path.segments.join("."),
                        _ => String::new(),
                    });
                    for m in &imp.methods {
                        let Some(minfo) =
                            self.symbols().lookup_method(&recv_name, &m.func.sig.name)
                        else {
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
                let sep = if ctx.declared_caps.is_empty() {
                    ""
                } else {
                    ", "
                };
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
                        self.require_unsafe(
                            &expr.span,
                            ctx,
                            &format!("Access to `static mut {name}`"),
                        );
                        self.require_cap(
                            "RawMem",
                            &expr.span,
                            ctx,
                            &format!("Access to `static mut {name}`"),
                        );
                    } else if !classify_ty(&st.ty, self.symbols()).deeply_immutable {
                        self.require_cap(
                            "Global",
                            &expr.span,
                            ctx,
                            &format!("Access to mutable static `{name}`"),
                        );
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
                            self.require_unsafe(
                                &expr.span,
                                ctx,
                                &format!("Call to `Hardware.{field}`"),
                            );
                        }
                    }
                }
                if let Some((finfo, _)) = self.resolve_callee_fn_info(&ctx.module_id, callee) {
                    if finfo.is_extern {
                        self.require_unsafe(
                            &expr.span,
                            ctx,
                            &format!("FFI call to extern `{}`", finfo.name),
                        );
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
            | ExprKind::Index {
                base: lhs,
                index: rhs,
            }
            | ExprKind::ArrayRepeat {
                elem: lhs,
                count: rhs,
            } => {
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

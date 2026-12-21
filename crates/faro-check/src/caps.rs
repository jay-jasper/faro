use faro_diag::{Diagnostic, JsonValue, PatchEdit, Span, VerifiedPatch};
use faro_syntax::ast::*;
use faro_types::symbols::{type_head_name, FnInfo, SymbolTable};
use faro_types::ty::{PrimTy, Ty};
use faro_types::value_form::classify_ty;
use faro_types::TypeCheckOutput;
use std::collections::{BTreeSet, HashMap};

const HOSTED_MAIN_ROOT_CAPS: &[&str] = &[
    "Alloc", "Async", "Clock", "Fs", "Env", "Process", "Io", "Net", "Ui", "Global", "RawMem", "Ffi",
];
const TEST_ROOT_CAPS: &[&str] = &["Alloc", "Async", "Global", "Hardware", "Ui"];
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

    // Pass 1: collect all private functions/methods/mod-fns and run least fixed-point inference per module
    analyzer.infer_all_private_uses(units);

    // Pass 2: validate statics, entry roots, pub fns, private fns (unsafe/with/async), mods, and impl methods
    for &(module_id, file) in units {
        analyzer.check_items(module_id, &file.items);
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

struct PrivTarget<'a> {
    module_id: String,
    key_name: String,
    is_bare_metal_entry: bool,
    decl: &'a FnDecl,
}

enum CalleeResolved<'a> {
    Fn {
        info: &'a FnInfo,
        priv_key: Option<(String, String)>,
    },
}

#[derive(Clone, Default)]
struct LocalScopes {
    scopes: Vec<BTreeSet<String>>,
}

impl LocalScopes {
    fn from_fn_params(params: &[Param]) -> Self {
        let mut s = BTreeSet::new();
        for p in params {
            if let Param::Named { name, .. } = p {
                s.insert(name.clone());
            }
        }
        Self { scopes: vec![s] }
    }

    fn push(&mut self) {
        self.scopes.push(BTreeSet::new());
    }

    fn pop(&mut self) {
        self.scopes.pop();
    }

    fn insert(&mut self, name: &str) {
        if name != "_" && name != "None" {
            if let Some(top) = self.scopes.last_mut() {
                top.insert(name.to_string());
            }
        }
    }

    fn bind_pattern(&mut self, pat: &Pattern) {
        match &pat.kind {
            PatternKind::Ident(name) => self.insert(name),
            PatternKind::Tuple(elems) | PatternKind::Call { args: elems, .. } => {
                for p in elems {
                    self.bind_pattern(p);
                }
            }
            _ => {}
        }
    }

    fn contains(&self, name: &str) -> bool {
        self.scopes.iter().rev().any(|s| s.contains(name))
    }
}

#[derive(Clone)]
struct CheckCtx {
    module_id: String,
    fn_name: String,
    fn_sig_span: Span,
    is_pub: bool,
    is_bare_metal_entry: bool,
    has_uses_clause: bool,
    has_uses_entries: bool,
    declared_caps: BTreeSet<String>,
    cap_params: BTreeSet<String>,
    with_caps: BTreeSet<String>,
    in_unsafe: bool,
    ret_fn_uses: Option<BTreeSet<String>>,
    locals: LocalScopes,
}

impl CheckCtx {
    fn has_cap(&self, cap: &str) -> bool {
        if self.declared_caps.contains(cap) || self.cap_params.contains(cap) {
            return true;
        }
        // Structural caps cannot be encapsulated by `with` (except `Alloc` explicitly bound in bare-metal entries)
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
    fn unwrap_parens(mut expr: &Expr) -> &Expr {
        while let ExprKind::Tuple(elems) = &expr.kind {
            if elems.len() == 1 {
                expr = &elems[0];
            } else {
                break;
            }
        }
        expr
    }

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

    fn type_expr_fn_uses(&self, ty: &TypeExpr) -> Option<BTreeSet<String>> {
        match ty {
            TypeExpr::Fn { uses, .. } => {
                let names: Vec<String> = uses.iter().map(|p| p.segments.join(".")).collect();
                Some(self.expand_uses(&names))
            }
            TypeExpr::Named { path, .. } => {
                let name = path.segments.join(".");
                if let Some(alias) = self.symbols().type_aliases.get(&name) {
                    if let Ty::Fn { uses, .. } = &alias.ty {
                        return Some(self.expand_uses(uses));
                    }
                }
                None
            }
            _ => None,
        }
    }

    fn collect_priv_targets<'b>(
        &mut self,
        module_id: &str,
        items: &'b [Item],
        out: &mut Vec<PrivTarget<'b>>,
    ) {
        for item in items {
            match &item.kind {
                ItemKind::Fn(f) => {
                    if !item.is_pub {
                        let is_test = item.attrs.iter().any(|a| a.name == "test");
                        if !is_test {
                            let is_bare_metal_entry = item.attrs.iter().any(|a| {
                                matches!(a.name.as_str(), "export" | "interrupt" | "panic_handler")
                            });
                            let key = (module_id.to_string(), f.sig.name.clone());
                            self.inferred_private_uses.insert(key, BTreeSet::new());
                            out.push(PrivTarget {
                                module_id: module_id.to_string(),
                                key_name: f.sig.name.clone(),
                                is_bare_metal_entry,
                                decl: f,
                            });
                        }
                    }
                }
                ItemKind::Impl(imp) => {
                    if imp.for_type.is_none() {
                        let recv_name = match &imp.target_or_trait {
                            TypeExpr::Named { path, .. } => path.segments.join("."),
                            _ => String::new(),
                        };
                        for m in &imp.methods {
                            if !m.is_pub {
                                let key_name = format!("{recv_name}.{}", m.func.sig.name);
                                let key = (module_id.to_string(), key_name.clone());
                                self.inferred_private_uses.insert(key, BTreeSet::new());
                                out.push(PrivTarget {
                                    module_id: module_id.to_string(),
                                    key_name,
                                    is_bare_metal_entry: false,
                                    decl: &m.func,
                                });
                            }
                        }
                    }
                }
                ItemKind::Mod(m) => {
                    if let Some(sub_items) = &m.items {
                        let sub_mod_id = format!("{module_id}::{}", m.name);
                        self.collect_priv_targets(&sub_mod_id, sub_items, out);
                    }
                }
                _ => {}
            }
        }
    }

    fn infer_all_private_uses(&mut self, units: &[(&str, &File)]) {
        let mut priv_targets: Vec<PrivTarget<'_>> = Vec::new();
        for &(module_id, file) in units {
            self.collect_priv_targets(module_id, &file.items, &mut priv_targets);
        }

        // Least fixed-point iteration
        loop {
            let mut changed = false;
            for target in &priv_targets {
                let mut needed = BTreeSet::new();
                let provided = BTreeSet::new();
                let ret_fn_uses = target
                    .decl
                    .sig
                    .ret
                    .as_ref()
                    .and_then(|r| self.type_expr_fn_uses(&r.ty));
                let mut locals = LocalScopes::from_fn_params(&target.decl.sig.params);
                self.collect_block_caps(
                    &target.module_id,
                    &target.decl.body,
                    target.is_bare_metal_entry,
                    ret_fn_uses.as_ref(),
                    true,
                    &provided,
                    &mut locals,
                    &mut needed,
                );
                let key = (target.module_id.clone(), target.key_name.clone());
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

    #[allow(clippy::too_many_arguments)]
    fn collect_block_caps(
        &self,
        module_id: &str,
        block: &Block,
        is_bare_metal_entry: bool,
        ret_fn_uses: Option<&BTreeSet<String>>,
        is_fn_tail_block: bool,
        provided: &BTreeSet<String>,
        locals: &mut LocalScopes,
        out: &mut BTreeSet<String>,
    ) {
        locals.push();
        let len = block.stmts.len();
        for (i, stmt) in block.stmts.iter().enumerate() {
            let tail_fn_uses = if is_fn_tail_block && i + 1 == len {
                ret_fn_uses
            } else {
                None
            };
            self.collect_stmt_caps(
                module_id,
                stmt,
                is_bare_metal_entry,
                ret_fn_uses,
                tail_fn_uses,
                provided,
                locals,
                out,
            );
        }
        locals.pop();
    }

    #[allow(clippy::too_many_arguments)]
    fn collect_stmt_caps(
        &self,
        module_id: &str,
        stmt: &Stmt,
        is_bare_metal_entry: bool,
        ret_fn_uses: Option<&BTreeSet<String>>,
        tail_fn_uses: Option<&BTreeSet<String>>,
        provided: &BTreeSet<String>,
        locals: &mut LocalScopes,
        out: &mut BTreeSet<String>,
    ) {
        match &stmt.kind {
            StmtKind::Let {
                pattern, ty, value, ..
            } => {
                let expected = ty.as_ref().and_then(|t| self.type_expr_fn_uses(t));
                self.collect_expr_caps(
                    module_id,
                    value,
                    is_bare_metal_entry,
                    ret_fn_uses,
                    expected.as_ref(),
                    provided,
                    locals,
                    out,
                );
                locals.bind_pattern(pattern);
            }
            StmtKind::Fail(value) => {
                self.collect_expr_caps(
                    module_id,
                    value,
                    is_bare_metal_entry,
                    ret_fn_uses,
                    None,
                    provided,
                    locals,
                    out,
                );
            }
            StmtKind::Expr(value) => {
                self.collect_expr_caps(
                    module_id,
                    value,
                    is_bare_metal_entry,
                    ret_fn_uses,
                    tail_fn_uses,
                    provided,
                    locals,
                    out,
                );
            }
            StmtKind::Return(Some(e)) => self.collect_expr_caps(
                module_id,
                e,
                is_bare_metal_entry,
                ret_fn_uses,
                ret_fn_uses,
                provided,
                locals,
                out,
            ),
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            StmtKind::While { cond, body, .. } => {
                self.collect_expr_caps(
                    module_id,
                    cond,
                    is_bare_metal_entry,
                    ret_fn_uses,
                    None,
                    provided,
                    locals,
                    out,
                );
                self.collect_block_caps(
                    module_id,
                    body,
                    is_bare_metal_entry,
                    ret_fn_uses,
                    false,
                    provided,
                    locals,
                    out,
                );
            }
            StmtKind::For {
                pattern,
                iter,
                body,
                ..
            } => {
                self.collect_expr_caps(
                    module_id,
                    iter,
                    is_bare_metal_entry,
                    ret_fn_uses,
                    None,
                    provided,
                    locals,
                    out,
                );
                locals.push();
                locals.bind_pattern(pattern);
                self.collect_block_caps(
                    module_id,
                    body,
                    is_bare_metal_entry,
                    ret_fn_uses,
                    false,
                    provided,
                    locals,
                    out,
                );
                locals.pop();
            }
            StmtKind::With { bindings, body } => {
                let mut inner_provided = provided.clone();
                for b in bindings {
                    self.collect_expr_caps(
                        module_id,
                        &b.value,
                        is_bare_metal_entry,
                        ret_fn_uses,
                        None,
                        provided,
                        locals,
                        out,
                    );
                    if b.cap_name != "Async" && (b.cap_name != "Alloc" || is_bare_metal_entry) {
                        inner_provided.insert(b.cap_name.clone());
                    }
                    for req in self.impl_required_caps(&b.cap_name, &b.value) {
                        if !provided.contains(&req) {
                            out.insert(req);
                        }
                    }
                }
                self.collect_block_caps(
                    module_id,
                    body,
                    is_bare_metal_entry,
                    ret_fn_uses,
                    tail_fn_uses.is_some(),
                    &inner_provided,
                    locals,
                    out,
                );
            }
            StmtKind::Assign { target, value } => {
                self.collect_expr_caps(
                    module_id,
                    target,
                    is_bare_metal_entry,
                    ret_fn_uses,
                    None,
                    provided,
                    locals,
                    out,
                );
                self.collect_expr_caps(
                    module_id,
                    value,
                    is_bare_metal_entry,
                    ret_fn_uses,
                    None,
                    provided,
                    locals,
                    out,
                );
            }
        }
    }

    fn record_cap(provided: &BTreeSet<String>, out: &mut BTreeSet<String>, cap: &str) {
        if cap == "Async" || !provided.contains(cap) {
            out.insert(cap.to_string());
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn collect_expr_caps(
        &self,
        module_id: &str,
        expr: &Expr,
        is_bare_metal_entry: bool,
        ret_fn_uses: Option<&BTreeSet<String>>,
        expected_fn_uses: Option<&BTreeSet<String>>,
        provided: &BTreeSet<String>,
        locals: &mut LocalScopes,
        out: &mut BTreeSet<String>,
    ) {
        match &expr.kind {
            ExprKind::Ident(name) => {
                if !locals.contains(name) {
                    if let Some(st) = self.symbols().statics.get(name) {
                        if st.is_mut {
                            Self::record_cap(provided, out, "RawMem");
                        } else if !classify_ty(&st.ty, self.symbols()).deeply_immutable {
                            Self::record_cap(provided, out, "Global");
                        }
                    }
                }
            }
            ExprKind::Call { callee, args } => {
                let param_fn_uses = self.call_arg_expected_fn_uses(module_id, callee, args, locals);
                for (i, a) in args.iter().enumerate() {
                    let arg_expected = param_fn_uses.get(i).and_then(|o| o.as_ref());
                    self.collect_expr_caps(
                        module_id,
                        &a.value,
                        is_bare_metal_entry,
                        ret_fn_uses,
                        arg_expected,
                        provided,
                        locals,
                        out,
                    );
                }
                for cap in self.call_required_caps(module_id, callee, args, locals) {
                    Self::record_cap(provided, out, &cap);
                }
                let callee_unwrapped = Self::unwrap_parens(callee);
                match &callee_unwrapped.kind {
                    ExprKind::Field { base, .. } => {
                        if !self.is_static_namespace_base(base, locals) {
                            self.collect_expr_caps(
                                module_id,
                                base,
                                is_bare_metal_entry,
                                ret_fn_uses,
                                None,
                                provided,
                                locals,
                                out,
                            );
                        }
                    }
                    ExprKind::Ident(name) if !self.symbols().statics.contains_key(name) => {}
                    _ => {
                        self.collect_expr_caps(
                            module_id,
                            callee,
                            is_bare_metal_entry,
                            ret_fn_uses,
                            None,
                            provided,
                            locals,
                            out,
                        );
                    }
                }
            }
            ExprKind::Unary { expr: e, .. }
            | ExprKind::Field { base: e, .. }
            | ExprKind::Await(e)
            | ExprKind::Try(e) => self.collect_expr_caps(
                module_id,
                e,
                is_bare_metal_entry,
                ret_fn_uses,
                None,
                provided,
                locals,
                out,
            ),
            ExprKind::Binary { lhs, rhs, .. }
            | ExprKind::Index {
                base: lhs,
                index: rhs,
            }
            | ExprKind::ArrayRepeat {
                elem: lhs,
                count: rhs,
            } => {
                self.collect_expr_caps(
                    module_id,
                    lhs,
                    is_bare_metal_entry,
                    ret_fn_uses,
                    None,
                    provided,
                    locals,
                    out,
                );
                self.collect_expr_caps(
                    module_id,
                    rhs,
                    is_bare_metal_entry,
                    ret_fn_uses,
                    None,
                    provided,
                    locals,
                    out,
                );
            }
            ExprKind::Tuple(es) if es.len() == 1 => {
                self.collect_expr_caps(
                    module_id,
                    &es[0],
                    is_bare_metal_entry,
                    ret_fn_uses,
                    expected_fn_uses,
                    provided,
                    locals,
                    out,
                );
            }
            ExprKind::Tuple(es) | ExprKind::Array(es) => {
                for e in es {
                    self.collect_expr_caps(
                        module_id,
                        e,
                        is_bare_metal_entry,
                        ret_fn_uses,
                        None,
                        provided,
                        locals,
                        out,
                    );
                }
            }
            ExprKind::Closure { params, body } => {
                let mut closure_caps = BTreeSet::new();
                if let Some(Ty::Fn { uses, .. }) = self.expr_ty(&expr.span) {
                    closure_caps.extend(self.expand_uses(uses));
                }
                if let Some(exp_uses) = expected_fn_uses {
                    closure_caps.extend(exp_uses.iter().cloned());
                }
                locals.push();
                for p in params {
                    locals.insert(&p.name);
                }
                if closure_caps.is_empty() {
                    self.collect_expr_caps(
                        module_id, body, false, None, None, provided, locals, out,
                    );
                } else {
                    let mut inner_provided = provided.clone();
                    inner_provided.extend(closure_caps.iter().cloned());
                    let mut body_out = BTreeSet::new();
                    self.collect_expr_caps(
                        module_id,
                        body,
                        false,
                        None,
                        None,
                        &inner_provided,
                        locals,
                        &mut body_out,
                    );
                    for c in body_out {
                        if !closure_caps.contains(&c) {
                            out.insert(c);
                        }
                    }
                }
                locals.pop();
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                self.collect_expr_caps(
                    module_id,
                    cond,
                    is_bare_metal_entry,
                    ret_fn_uses,
                    None,
                    provided,
                    locals,
                    out,
                );
                self.collect_block_caps(
                    module_id,
                    then_block,
                    is_bare_metal_entry,
                    expected_fn_uses.or(ret_fn_uses),
                    expected_fn_uses.is_some(),
                    provided,
                    locals,
                    out,
                );
                if let Some(eb) = else_branch {
                    self.collect_expr_caps(
                        module_id,
                        eb,
                        is_bare_metal_entry,
                        ret_fn_uses,
                        expected_fn_uses,
                        provided,
                        locals,
                        out,
                    );
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.collect_expr_caps(
                    module_id,
                    scrutinee,
                    is_bare_metal_entry,
                    ret_fn_uses,
                    None,
                    provided,
                    locals,
                    out,
                );
                for arm in arms {
                    locals.push();
                    locals.bind_pattern(&arm.pattern);
                    match &arm.body {
                        ArmBody::Expr(e) => self.collect_expr_caps(
                            module_id,
                            e,
                            is_bare_metal_entry,
                            ret_fn_uses,
                            expected_fn_uses,
                            provided,
                            locals,
                            out,
                        ),
                        ArmBody::Fail(e) => self.collect_expr_caps(
                            module_id,
                            e,
                            is_bare_metal_entry,
                            ret_fn_uses,
                            None,
                            provided,
                            locals,
                            out,
                        ),
                        ArmBody::Return(Some(e)) => self.collect_expr_caps(
                            module_id,
                            e,
                            is_bare_metal_entry,
                            ret_fn_uses,
                            ret_fn_uses,
                            provided,
                            locals,
                            out,
                        ),
                        _ => {}
                    }
                    locals.pop();
                }
            }
            ExprKind::Unsafe(b) | ExprKind::Comptime(b) | ExprKind::Block(b) => {
                self.collect_block_caps(
                    module_id,
                    b,
                    is_bare_metal_entry,
                    expected_fn_uses.or(ret_fn_uses),
                    expected_fn_uses.is_some(),
                    provided,
                    locals,
                    out,
                );
            }
            _ => {}
        }
    }

    fn is_static_namespace_base(&self, base: &Expr, locals: &LocalScopes) -> bool {
        let base_unwrapped = Self::unwrap_parens(base);
        if self.expr_ty(&base.span).is_some() || self.expr_ty(&base_unwrapped.span).is_some() {
            return false;
        }
        if let ExprKind::Ident(name) = &base_unwrapped.kind {
            if locals.contains(name) {
                return false;
            }
            return self.symbols().caps.contains_key(name)
                || self.symbols().structs.contains_key(name)
                || self.symbols().enums.contains_key(name)
                || self.symbols().mod_fns.keys().any(|(m, _)| m == name)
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

    fn resolve_callee(
        &self,
        module_id: &str,
        callee: &Expr,
        locals: &LocalScopes,
    ) -> Option<CalleeResolved<'a>> {
        let callee = Self::unwrap_parens(callee);
        match &callee.kind {
            ExprKind::Ident(name) => {
                if locals.contains(name) {
                    return None;
                }
                if let Some((_, mod_name)) = module_id.rsplit_once("::") {
                    if let Some(mf) = self
                        .symbols()
                        .mod_fns
                        .get(&(mod_name.to_string(), name.clone()))
                    {
                        let priv_key = if !mf.is_pub {
                            Some((mf.module_id.clone(), mf.name.clone()))
                        } else {
                            None
                        };
                        return Some(CalleeResolved::Fn { info: mf, priv_key });
                    }
                }
                if let Some(f) = self
                    .symbols()
                    .private_fns
                    .get(&(module_id.to_string(), name.clone()))
                {
                    return Some(CalleeResolved::Fn {
                        info: f,
                        priv_key: Some((module_id.to_string(), name.clone())),
                    });
                }
                self.symbols().fns.get(name).map(|f| CalleeResolved::Fn {
                    info: f,
                    priv_key: None,
                })
            }
            ExprKind::Field { base, field } => {
                let base_unwrapped = Self::unwrap_parens(base);
                if self.expr_ty(&base.span).is_none()
                    && self.expr_ty(&base_unwrapped.span).is_none()
                {
                    if let ExprKind::Ident(head) = &base_unwrapped.kind {
                        if locals.contains(head) {
                            return None;
                        }
                        if let Some(op) = self.symbols().lookup_cap_op(head, field) {
                            return Some(CalleeResolved::Fn {
                                info: op,
                                priv_key: None,
                            });
                        }
                        if let Some(mf) = self.symbols().mod_fns.get(&(head.clone(), field.clone()))
                        {
                            let priv_key = if !mf.is_pub {
                                Some((mf.module_id.clone(), mf.name.clone()))
                            } else {
                                None
                            };
                            return Some(CalleeResolved::Fn { info: mf, priv_key });
                        }
                        if self.symbols().structs.contains_key(head)
                            || self.symbols().enums.contains_key(head)
                            || PrimTy::from_name(head).is_some()
                        {
                            if let Some(m) = self.symbols().lookup_method(head, field) {
                                let key = (m.module_id.clone(), format!("{head}.{field}"));
                                let priv_key = if self.inferred_private_uses.contains_key(&key) {
                                    Some(key)
                                } else {
                                    None
                                };
                                return Some(CalleeResolved::Fn { info: m, priv_key });
                            }
                        }
                    }
                    return None;
                }
                let base_ty = self
                    .expr_ty(&base.span)
                    .or_else(|| self.expr_ty(&base_unwrapped.span))?;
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
                self.symbols().lookup_method(&head, field).map(|m| {
                    let key = (m.module_id.clone(), format!("{head}.{field}"));
                    let priv_key = if self.inferred_private_uses.contains_key(&key) {
                        Some(key)
                    } else {
                        None
                    };
                    CalleeResolved::Fn { info: m, priv_key }
                })
            }
            _ => None,
        }
    }

    fn call_arg_expected_fn_uses(
        &self,
        module_id: &str,
        callee: &Expr,
        args: &[CallArg],
        locals: &LocalScopes,
    ) -> Vec<Option<BTreeSet<String>>> {
        let callee_unwrapped = Self::unwrap_parens(callee);
        if let Some(CalleeResolved::Fn { info: finfo, .. }) =
            self.resolve_callee(module_id, callee_unwrapped, locals)
        {
            let params: Vec<(Option<&str>, Option<BTreeSet<String>>)> = finfo
                .params
                .iter()
                .filter(|p| !p.is_self)
                .map(|p| {
                    let uses = if let Ty::Fn { uses, .. } = &p.ty {
                        let concrete: Vec<String> = uses
                            .iter()
                            .filter(|u| !finfo.cap_params.contains(u))
                            .cloned()
                            .collect();
                        if concrete.is_empty() {
                            None
                        } else {
                            Some(self.expand_uses(&concrete))
                        }
                    } else {
                        None
                    };
                    (p.name.as_deref(), uses)
                })
                .collect();
            return args
                .iter()
                .enumerate()
                .map(|(i, arg)| {
                    if let Some(ref name) = arg.name {
                        params
                            .iter()
                            .find(|(pname, _)| *pname == Some(name.as_str()))
                            .and_then(|(_, u)| u.clone())
                    } else {
                        params.get(i).and_then(|(_, u)| u.clone())
                    }
                })
                .collect();
        }
        if let Some(Ty::Fn { params, .. }) = self
            .expr_ty(&callee.span)
            .or_else(|| self.expr_ty(&callee_unwrapped.span))
        {
            return args
                .iter()
                .enumerate()
                .map(|(i, _)| {
                    params.get(i).and_then(|(_, ty)| {
                        if let Ty::Fn { uses, .. } = ty {
                            if uses.is_empty() {
                                None
                            } else {
                                Some(self.expand_uses(uses))
                            }
                        } else {
                            None
                        }
                    })
                })
                .collect();
        }
        vec![None; args.len()]
    }

    fn call_required_caps(
        &self,
        module_id: &str,
        callee: &Expr,
        args: &[CallArg],
        locals: &LocalScopes,
    ) -> BTreeSet<String> {
        let mut caps = BTreeSet::new();
        let callee_unwrapped = Self::unwrap_parens(callee);
        if let Some(CalleeResolved::Fn {
            info: finfo,
            priv_key,
        }) = self.resolve_callee(module_id, callee_unwrapped, locals)
        {
            if finfo.is_extern {
                caps.insert("Ffi".to_string());
            }
            if let Some(key) = priv_key {
                if let Some(inferred) = self.inferred_private_uses.get(&key) {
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
        } else if let Some(Ty::Fn { uses, .. }) = self
            .expr_ty(&callee.span)
            .or_else(|| self.expr_ty(&callee_unwrapped.span))
        {
            caps.extend(self.expand_uses(uses));
        }
        caps
    }

    fn check_items(&mut self, module_id: &str, items: &[Item]) {
        for item in items {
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
                    let is_bare_metal_entry = is_export || is_interrupt || is_panic;

                    let finfo = if let Some((_, mod_name)) = module_id.rsplit_once("::") {
                        self.symbols()
                            .mod_fns
                            .get(&(mod_name.to_string(), f.sig.name.clone()))
                    } else if item.is_pub {
                        self.symbols().fns.get(&f.sig.name)
                    } else {
                        self.symbols()
                            .private_fns
                            .get(&(module_id.to_string(), f.sig.name.clone()))
                            .or_else(|| self.symbols().fns.get(&f.sig.name))
                    };
                    let Some(info) = finfo else { continue };

                    let declared = if is_test {
                        if item.is_pub && info.has_uses_clause {
                            self.expand_uses(&info.uses)
                        } else {
                            TEST_ROOT_CAPS.iter().map(|s| (*s).to_string()).collect()
                        }
                    } else if item.is_pub {
                        self.expand_uses(&info.uses)
                    } else {
                        self.inferred_private_uses
                            .get(&(module_id.to_string(), f.sig.name.clone()))
                            .cloned()
                            .unwrap_or_default()
                    };

                    // Validate entry root capabilities (§5.4)
                    if is_test {
                        if item.is_pub && info.has_uses_clause {
                            self.check_root_caps(
                                &f.sig.name,
                                &declared,
                                TEST_ROOT_CAPS,
                                &f.sig.span,
                            );
                        }
                    } else if is_interrupt || is_panic || (is_export && f.sig.name == "kmain") {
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

                    let ret_fn_uses = f
                        .sig
                        .ret
                        .as_ref()
                        .and_then(|r| self.type_expr_fn_uses(&r.ty));

                    let mut ctx = CheckCtx {
                        module_id: module_id.to_string(),
                        fn_name: f.sig.name.clone(),
                        fn_sig_span: f.sig.span.clone(),
                        is_pub: item.is_pub,
                        is_bare_metal_entry,
                        has_uses_clause: f.sig.has_uses_clause,
                        has_uses_entries: !f.sig.uses.is_empty(),
                        declared_caps: declared,
                        cap_params: info.cap_params.iter().cloned().collect(),
                        with_caps: BTreeSet::new(),
                        in_unsafe: false,
                        ret_fn_uses,
                        locals: LocalScopes::from_fn_params(&f.sig.params),
                    };
                    self.check_block(&f.body, true, &mut ctx);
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
                    let trait_name = imp.for_type.as_ref().map(|_| match &imp.target_or_trait {
                        TypeExpr::Named { path, .. } => path.segments.join("."),
                        _ => String::new(),
                    });
                    for m in &imp.methods {
                        let Some(minfo) = self.symbols().lookup_impl_method(
                            trait_name.as_deref(),
                            &recv_name,
                            &m.func.sig.name,
                        ) else {
                            continue;
                        };
                        let key_name = format!("{recv_name}.{}", m.func.sig.name);
                        let is_private_inherent = imp.for_type.is_none() && !m.is_pub;
                        let mut declared = if is_private_inherent {
                            self.inferred_private_uses
                                .get(&(module_id.to_string(), key_name.clone()))
                                .cloned()
                                .unwrap_or_default()
                        } else {
                            self.expand_uses(&minfo.uses)
                        };
                        declared.extend(impl_uses.iter().cloned());
                        self.fn_available_caps
                            .insert((module_id.to_string(), key_name.clone()), declared.clone());
                        let ret_fn_uses = m
                            .func
                            .sig
                            .ret
                            .as_ref()
                            .and_then(|r| self.type_expr_fn_uses(&r.ty));
                        let mut ctx = CheckCtx {
                            module_id: module_id.to_string(),
                            fn_name: key_name,
                            fn_sig_span: m.func.sig.span.clone(),
                            is_pub: m.is_pub || imp.for_type.is_some(),
                            is_bare_metal_entry: false,
                            has_uses_clause: m.func.sig.has_uses_clause,
                            has_uses_entries: !m.func.sig.uses.is_empty(),
                            declared_caps: declared,
                            cap_params: minfo.cap_params.iter().cloned().collect(),
                            with_caps: BTreeSet::new(),
                            in_unsafe: false,
                            ret_fn_uses,
                            locals: LocalScopes::from_fn_params(&m.func.sig.params),
                        };
                        self.check_block(&m.func.body, true, &mut ctx);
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
                let sep = if ctx.has_uses_entries { ", " } else { "" };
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

    fn check_block(&mut self, block: &Block, is_tail_block: bool, ctx: &mut CheckCtx) {
        ctx.locals.push();
        let len = block.stmts.len();
        for (i, stmt) in block.stmts.iter().enumerate() {
            let is_tail_stmt = is_tail_block && i + 1 == len;
            self.check_stmt(stmt, is_tail_stmt, ctx);
        }
        ctx.locals.pop();
    }

    fn check_stmt(&mut self, stmt: &Stmt, is_tail_stmt: bool, ctx: &mut CheckCtx) {
        match &stmt.kind {
            StmtKind::Let {
                pattern, ty, value, ..
            } => {
                let expected = ty.as_ref().and_then(|t| self.type_expr_fn_uses(t));
                self.check_expr(value, false, expected.as_ref(), ctx);
                ctx.locals.bind_pattern(pattern);
            }
            StmtKind::Fail(value) => {
                self.check_expr(value, false, None, ctx);
            }
            StmtKind::Expr(value) => {
                let expected = if is_tail_stmt {
                    ctx.ret_fn_uses.clone()
                } else {
                    None
                };
                self.check_expr(value, false, expected.as_ref(), ctx);
            }
            StmtKind::Return(Some(e)) => {
                let expected = ctx.ret_fn_uses.clone();
                self.check_expr(e, false, expected.as_ref(), ctx);
            }
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            StmtKind::While { cond, body, .. } => {
                self.check_expr(cond, false, None, ctx);
                self.check_block(body, false, ctx);
            }
            StmtKind::For {
                pattern,
                iter,
                body,
                ..
            } => {
                self.check_expr(iter, false, None, ctx);
                ctx.locals.push();
                ctx.locals.bind_pattern(pattern);
                self.check_block(body, false, ctx);
                ctx.locals.pop();
            }
            StmtKind::With { bindings, body } => {
                let mut added_caps = Vec::new();
                for b in bindings {
                    self.check_expr(&b.value, false, None, ctx);
                    if b.cap_name == "Async" {
                        self.diagnostics.push(Diagnostic::error(
                            "E_STRUCTURAL_CAP_WITH",
                            b.span.clone(),
                            "Structural capability `Async` cannot be bound with `with`.",
                        ));
                        continue;
                    }
                    if b.cap_name == "Alloc" && !ctx.is_bare_metal_entry {
                        self.diagnostics.push(Diagnostic::error(
                            "E_STRUCTURAL_CAP_WITH",
                            b.span.clone(),
                            "Structural capability `Alloc` can only be bound with `with` inside bare-metal entry functions (`@export`, `@interrupt`, `@panic_handler`).",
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
                self.check_block(body, is_tail_stmt, ctx);
                for c in added_caps {
                    ctx.with_caps.remove(&c);
                }
            }
            StmtKind::Assign { target, value } => {
                self.check_expr(target, false, None, ctx);
                self.check_expr(value, false, None, ctx);
            }
        }
    }

    fn check_expr(
        &mut self,
        expr: &Expr,
        immediately_awaited: bool,
        expected_fn_uses: Option<&BTreeSet<String>>,
        ctx: &mut CheckCtx,
    ) {
        match &expr.kind {
            ExprKind::Ident(name) => {
                if !ctx.locals.contains(name) {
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
            }
            ExprKind::Await(inner) => {
                if !matches!(Self::unwrap_parens(inner).kind, ExprKind::Call { .. }) {
                    self.diagnostics.push(Diagnostic::error(
                        "E_AWAIT_NON_ASYNC",
                        expr.span.clone(),
                        "`.await` can only be applied to a call requiring `Async`.",
                    ));
                }
                self.check_expr(inner, true, None, ctx);
            }
            ExprKind::Call { callee, args } => {
                let param_fn_uses =
                    self.call_arg_expected_fn_uses(&ctx.module_id, callee, args, &ctx.locals);
                for (i, a) in args.iter().enumerate() {
                    let arg_expected = param_fn_uses.get(i).and_then(|o| o.as_ref());
                    self.check_expr(&a.value, false, arg_expected, ctx);
                }
                let callee_unwrapped = Self::unwrap_parens(callee);
                match &callee_unwrapped.kind {
                    ExprKind::Field { base, .. } => {
                        if !self.is_static_namespace_base(base, &ctx.locals) {
                            self.check_expr(base, false, None, ctx);
                        }
                    }
                    ExprKind::Ident(name) if !self.symbols().statics.contains_key(name) => {}
                    _ => {
                        self.check_expr(callee, false, None, ctx);
                    }
                }

                // Check privileged unsafe ops: `Hardware.map`, `Hardware.asm`, `extern` calls
                if let ExprKind::Field { base, field } = &callee_unwrapped.kind {
                    let base_unwrapped = Self::unwrap_parens(base);
                    if self.expr_ty(&base.span).is_none()
                        && self.expr_ty(&base_unwrapped.span).is_none()
                    {
                        if let ExprKind::Ident(head) = &base_unwrapped.kind {
                            if head == "Hardware"
                                && matches!(field.as_str(), "map" | "asm")
                                && !ctx.locals.contains(head)
                            {
                                self.require_unsafe(
                                    &expr.span,
                                    ctx,
                                    &format!("Call to `Hardware.{field}`"),
                                );
                            }
                        }
                    }
                }
                if let Some(CalleeResolved::Fn { info: finfo, .. }) =
                    self.resolve_callee(&ctx.module_id, callee_unwrapped, &ctx.locals)
                {
                    if finfo.is_extern {
                        self.require_unsafe(
                            &expr.span,
                            ctx,
                            &format!("FFI call to extern `{}`", finfo.name),
                        );
                    }
                }

                let reqs = self.call_required_caps(&ctx.module_id, callee, args, &ctx.locals);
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
                self.check_block(b, expected_fn_uses.is_some(), ctx);
                ctx.in_unsafe = prev;
            }
            ExprKind::Comptime(b) | ExprKind::Block(b) => {
                self.check_block(b, expected_fn_uses.is_some(), ctx);
            }
            ExprKind::Unary { expr: e, .. }
            | ExprKind::Field { base: e, .. }
            | ExprKind::Try(e) => self.check_expr(e, false, None, ctx),
            ExprKind::Binary { lhs, rhs, .. }
            | ExprKind::Index {
                base: lhs,
                index: rhs,
            }
            | ExprKind::ArrayRepeat {
                elem: lhs,
                count: rhs,
            } => {
                self.check_expr(lhs, false, None, ctx);
                self.check_expr(rhs, false, None, ctx);
            }
            ExprKind::Tuple(es) if es.len() == 1 => {
                self.check_expr(&es[0], immediately_awaited, expected_fn_uses, ctx);
            }
            ExprKind::Tuple(es) | ExprKind::Array(es) => {
                for e in es {
                    self.check_expr(e, false, None, ctx);
                }
            }
            ExprKind::Closure { params, body } => {
                // Closure body is its own `unsafe` boundary; grant capabilities declared on the
                // closure's own `Ty::Fn.uses` so escaping closures do not require those caps on the factory.
                let mut closure_caps = BTreeSet::new();
                if let Some(Ty::Fn { uses, .. }) = self.expr_ty(&expr.span) {
                    closure_caps.extend(self.expand_uses(uses));
                }
                if let Some(exp_uses) = expected_fn_uses {
                    closure_caps.extend(exp_uses.iter().cloned());
                }
                let prev_unsafe = ctx.in_unsafe;
                ctx.in_unsafe = false;
                let mut added_with = Vec::new();
                let mut added_decl = Vec::new();
                for cap in closure_caps {
                    if cap == "Async" {
                        if ctx.declared_caps.insert(cap.clone()) {
                            added_decl.push(cap);
                        }
                    } else if ctx.with_caps.insert(cap.clone()) {
                        added_with.push(cap);
                    }
                }
                ctx.locals.push();
                for p in params {
                    ctx.locals.insert(&p.name);
                }
                self.check_expr(body, false, None, ctx);
                ctx.locals.pop();
                for c in added_with {
                    ctx.with_caps.remove(&c);
                }
                for c in added_decl {
                    ctx.declared_caps.remove(&c);
                }
                ctx.in_unsafe = prev_unsafe;
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                self.check_expr(cond, false, None, ctx);
                self.check_block(then_block, expected_fn_uses.is_some(), ctx);
                if let Some(eb) = else_branch {
                    self.check_expr(eb, false, expected_fn_uses, ctx);
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.check_expr(scrutinee, false, None, ctx);
                for arm in arms {
                    ctx.locals.push();
                    ctx.locals.bind_pattern(&arm.pattern);
                    match &arm.body {
                        ArmBody::Expr(e) => self.check_expr(e, false, expected_fn_uses, ctx),
                        ArmBody::Fail(e) => self.check_expr(e, false, None, ctx),
                        ArmBody::Return(Some(e)) => {
                            let expected = ctx.ret_fn_uses.clone();
                            self.check_expr(e, false, expected.as_ref(), ctx);
                        }
                        _ => {}
                    }
                    ctx.locals.pop();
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

    #[test]
    fn rejects_with_alloc_outside_bare_metal_and_allows_in_bare_metal() {
        let src = r#"
pub struct BumpAlloc {}
impl Alloc for BumpAlloc {
    fn alloc(inout self, size: usize, align: usize) -> usize { return 0 }
    fn free(inout self, ptr: usize, size: usize, align: usize) {}
}
pub fn bad_hosted() {
    let mut a = BumpAlloc()
    with { Alloc: inout a } {
        let _x = 1
    }
}
@export("C")
pub fn kmain() -> Never uses [Hardware] {
    let mut a = BumpAlloc()
    with { Alloc: inout a } {
        let _x = 1
    }
    while true {}
}
"#;
        let out = run_caps(src);
        let codes: Vec<&str> = out.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(
            codes,
            vec!["E_STRUCTURAL_CAP_WITH"],
            "{:#?}",
            out.diagnostics
        );
    }

    #[test]
    fn rejects_disallowed_test_root_caps_when_uses_declared() {
        let src = r#"
@test
pub fn bad() uses [Clock] {}

@test
pub fn ok_default() {}

@test
pub fn ok_declared() uses [Alloc, Hardware, Ui] {}
"#;
        let out = run_caps(src);
        let codes: Vec<&str> = out.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(
            codes,
            vec!["E_ROOT_CAP_DISALLOWED"],
            "{:#?}",
            out.diagnostics
        );
    }

    #[test]
    fn infers_private_inherent_method_and_inline_mod_fn_caps() {
        let src = r#"
pub struct Timer {}
impl Timer {
    fn read_now(self) -> u64 {
        return Clock.now()
    }
    pub fn pub_read(self) -> u64 uses [Clock] {
        return self.read_now()
    }
    pub fn bad_read(self) -> u64 {
        return self.read_now()
    }
}
mod inner {
    fn helper() -> u64 {
        return Clock.now()
    }
    pub fn ok() -> u64 uses [Clock] {
        return helper()
    }
}
pub fn call_mod_ok() -> u64 uses [Clock] {
    return inner.helper()
}
pub fn call_mod_bad() -> u64 {
    return inner.helper()
}
"#;
        let out = run_caps(src);
        assert!(
            out.inferred_private_uses[&("t.faro".into(), "Timer.read_now".into())]
                .contains("Clock")
        );
        assert!(
            out.inferred_private_uses[&("t.faro::inner".into(), "helper".into())].contains("Clock")
        );
        let missing_fns: Vec<&str> = out
            .diagnostics
            .iter()
            .filter(|d| d.code == "E_CAP_MISSING")
            .filter_map(|d| d.context.get("fn"))
            .filter_map(|v| match v {
                JsonValue::Str(s) => Some(s.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            missing_fns,
            vec!["Timer.bad_read", "call_mod_bad"],
            "{:#?}",
            out.diagnostics
        );
    }

    #[test]
    fn escaping_closure_grants_declared_uses_and_resets_unsafe_boundary() {
        let src = r#"
pub cap Rpc {
    fn ping(self) -> u64
}
type Fetcher = fn() -> u64 uses [Rpc]
type HwWorker = fn() -> Never uses [Hardware]

pub fn make_fetcher() -> Fetcher {
    return || Rpc.ping()
}
pub fn let_fetcher() -> u64 uses [Rpc] {
    let f: fn() -> u64 uses [Rpc] = || Rpc.ping()
    return f()
}
pub fn bad_unsafe_closure() -> HwWorker {
    return unsafe {
        || {
            Hardware.asm("wfi")
            while true {}
        }
    }
}
"#;
        let out = run_caps(src);
        let codes: Vec<&str> = out.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(codes, vec!["E_UNSAFE_REQUIRED"], "{:#?}", out.diagnostics);
    }

    #[test]
    fn rejects_await_on_non_call_and_static_string() {
        let src = r#"
static S: String = "a"

pub fn bad_await(x: u64) -> u64 {
    return x.await
}
"#;
        let out = run_caps(src);
        let codes: Vec<&str> = out.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_AWAIT_NON_ASYNC"), "{codes:?}");
        assert!(codes.contains(&"E_STATIC_SHARED_FORBIDDEN"), "{codes:?}");
    }

    fn missing_cap_fns(out: &CapAnalysis) -> Vec<String> {
        out.diagnostics
            .iter()
            .filter(|d| d.code == "E_CAP_MISSING")
            .filter_map(|d| d.context.get("fn"))
            .filter_map(|v| match v {
                JsonValue::Str(s) => Some(s.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn named_arg_closure_uses_match_parameter_names() {
        let src = r#"
pub fn run(n: u64, f: fn() -> u64 uses [Clock]) -> u64 uses [Clock] {
    return f() + n
}
pub fn named_ok() -> u64 uses [Clock] {
    return run(f: || Clock.now(), n: 1)
}
"#;
        let out = run_caps(src);
        assert!(out.diagnostics.is_empty(), "{:#?}", out.diagnostics);
    }

    #[test]
    fn traverses_indirect_and_parenthesized_callees() {
        let src = r#"
type Getter = fn() -> u64
fn get_cb() -> Getter {
    let _t = Clock.now()
    return || 1
}
fn helper() -> u64 {
    return Clock.now()
}
fn outer() -> u64 {
    return (helper)()
}
pub fn bad_chain() -> u64 {
    return get_cb()()
}
pub fn bad_paren_chain() -> u64 {
    return (get_cb())()
}
pub fn bad_paren_priv() -> u64 {
    return (helper)()
}
"#;
        let out = run_caps(src);
        assert!(
            out.inferred_private_uses[&("t.faro".into(), "outer".into())].contains("Clock"),
            "{:#?}",
            out.inferred_private_uses
        );
        assert_eq!(
            missing_cap_fns(&out),
            vec!["bad_chain", "bad_paren_chain", "bad_paren_priv"],
            "{:#?}",
            out.diagnostics
        );
    }

    #[test]
    fn locals_shadowing_statics_do_not_require_unsafe() {
        let src = r#"
static mut COUNTER: u64 = 0
pub fn ok_let() -> u64 {
    let COUNTER: u64 = 1
    return COUNTER
}
pub fn ok_param(COUNTER: u64) -> u64 {
    return COUNTER
}
pub fn bad_global() -> u64 {
    return COUNTER
}
mod inner {
    fn helper() -> u64 {
        return Clock.now()
    }
}
pub struct Probe {}
impl Probe {
    pub fn helper(self) -> u64 {
        return 0
    }
}
pub fn ok_mod_shadow(inner: Probe) -> u64 {
    return inner.helper()
}
pub fn ok_mod_let_shadow() -> u64 {
    let inner = Probe()
    return inner.helper()
}
"#;
        let out = run_caps(src);
        let codes: Vec<&str> = out.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(
            codes,
            vec!["E_UNSAFE_REQUIRED", "E_CAP_MISSING"],
            "{:#?}",
            out.diagnostics
        );
        assert_eq!(missing_cap_fns(&out), vec!["bad_global"]);
    }

    #[test]
    fn cap_missing_patch_separator_follows_uses_entries() {
        let src = "pub cap Empty = []\npub fn a() -> u64 uses [Empty] {\n    return Clock.now()\n}\npub fn b() -> u64 uses [] {\n    return Clock.now()\n}\n";
        let out = run_caps(src);
        let mut patched = src.to_string();
        let mut edits: Vec<&PatchEdit> = out
            .diagnostics
            .iter()
            .filter(|d| d.code == "E_CAP_MISSING")
            .map(|d| &d.verified_patches[0].edits[0])
            .collect();
        assert_eq!(edits.len(), 2, "{:#?}", out.diagnostics);
        edits.sort_by_key(|e| std::cmp::Reverse(e.start));
        for e in edits {
            patched.replace_range(e.start..e.end, &e.replacement);
        }
        assert!(patched.contains("uses [Empty, Clock]"), "{patched}");
        assert!(patched.contains("uses [Clock]"), "{patched}");
    }
}

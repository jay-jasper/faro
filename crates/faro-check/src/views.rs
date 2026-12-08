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
        checker.check_items(module_id, &file.items);
    }
    checker.diagnostics
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct BindingId(usize);

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Origin {
    /// Content borrowed through a `view` parameter (survives the call)
    ParamContent(BindingId, String),
    /// Direct borrow of a non-view parameter (survives the call)
    ParamDirect(BindingId, String),
    /// Direct borrow of a local variable (cannot escape function; freezes local while live)
    LocalDirect(BindingId, String),
    /// Borrow of a non-view field/subplace of a `view` parameter's own storage
    ViewSelfStorage(BindingId, String),
}

struct BindingTable {
    next_id: usize,
    span_to_binding: HashMap<(String, usize, usize), BindingId>,
    pat_to_binding: HashMap<(String, usize, usize), BindingId>,
    binding_loop_depth: HashMap<BindingId, usize>,
    last_use: HashMap<BindingId, usize>,
    param_bindings: Vec<(BindingId, String, Ty)>,
}

impl BindingTable {
    fn new() -> Self {
        Self {
            next_id: 0,
            span_to_binding: HashMap::new(),
            pat_to_binding: HashMap::new(),
            binding_loop_depth: HashMap::new(),
            last_use: HashMap::new(),
            param_bindings: Vec::new(),
        }
    }

    fn span_key(span: &Span) -> (String, usize, usize) {
        (span.file.clone(), span.start, span.end)
    }

    fn fresh(&mut self, loop_depth: usize) -> BindingId {
        let id = BindingId(self.next_id);
        self.next_id += 1;
        self.binding_loop_depth.insert(id, loop_depth);
        id
    }

    fn bind_pattern(
        &mut self,
        pat: &Pattern,
        scope: &mut HashMap<String, BindingId>,
        loop_depth: usize,
    ) {
        match &pat.kind {
            PatternKind::Ident(name) if name != "_" && name != "None" => {
                let id = self.fresh(loop_depth);
                self.pat_to_binding.insert(Self::span_key(&pat.span), id);
                scope.insert(name.clone(), id);
            }
            PatternKind::Tuple(elems) => {
                for p in elems {
                    self.bind_pattern(p, scope, loop_depth);
                }
            }
            PatternKind::Call { args, .. } => {
                for p in args {
                    self.bind_pattern(p, scope, loop_depth);
                }
            }
            _ => {}
        }
    }

    fn record_use(&mut self, id: BindingId, span: &Span, loop_ends: &[usize]) {
        self.span_to_binding.insert(Self::span_key(span), id);
        let depth = self.binding_loop_depth.get(&id).copied().unwrap_or(0);
        let effective_end = if depth < loop_ends.len() {
            span.end.max(loop_ends[depth])
        } else {
            span.end
        };
        let entry = self.last_use.entry(id).or_insert(0);
        if effective_end > *entry {
            *entry = effective_end;
        }
    }

    fn resolve_block(
        &mut self,
        block: &Block,
        scope: &HashMap<String, BindingId>,
        loop_ends: &[usize],
    ) {
        let mut block_scope = scope.clone();
        let depth = loop_ends.len();
        for stmt in &block.stmts {
            match &stmt.kind {
                StmtKind::Let { pattern, value, .. } => {
                    self.resolve_expr(value, &block_scope, loop_ends);
                    self.bind_pattern(pattern, &mut block_scope, depth);
                }
                StmtKind::Return(Some(e)) | StmtKind::Fail(e) | StmtKind::Expr(e) => {
                    self.resolve_expr(e, &block_scope, loop_ends);
                }
                StmtKind::While { cond, body, .. } => {
                    let mut inner_ends = loop_ends.to_vec();
                    inner_ends.push(stmt.span.end);
                    self.resolve_expr(cond, &block_scope, &inner_ends);
                    self.resolve_block(body, &block_scope, &inner_ends);
                }
                StmtKind::For {
                    pattern,
                    iter,
                    body,
                    ..
                } => {
                    self.resolve_expr(iter, &block_scope, loop_ends);
                    let mut inner_ends = loop_ends.to_vec();
                    inner_ends.push(stmt.span.end);
                    let mut inner_scope = block_scope.clone();
                    self.bind_pattern(pattern, &mut inner_scope, inner_ends.len());
                    self.resolve_block(body, &inner_scope, &inner_ends);
                }
                StmtKind::With { bindings, body } => {
                    for b in bindings {
                        self.resolve_expr(&b.value, &block_scope, loop_ends);
                    }
                    self.resolve_block(body, &block_scope, loop_ends);
                }
                StmtKind::Assign { target, value } => {
                    self.resolve_expr(target, &block_scope, loop_ends);
                    self.resolve_expr(value, &block_scope, loop_ends);
                }
                StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            }
        }
    }

    fn resolve_expr(
        &mut self,
        expr: &Expr,
        scope: &HashMap<String, BindingId>,
        loop_ends: &[usize],
    ) {
        match &expr.kind {
            ExprKind::Ident(name) => {
                if let Some(&id) = scope.get(name) {
                    self.record_use(id, &expr.span, loop_ends);
                }
            }
            ExprKind::SelfRef => {
                if let Some(&id) = scope.get("self") {
                    self.record_use(id, &expr.span, loop_ends);
                }
            }
            ExprKind::Call { callee, args } => {
                self.resolve_expr(callee, scope, loop_ends);
                for a in args {
                    self.resolve_expr(&a.value, scope, loop_ends);
                }
            }
            ExprKind::Closure { params, body } => {
                let mut inner_scope = scope.clone();
                let depth = loop_ends.len();
                for p in params {
                    let id = self.fresh(depth);
                    self.pat_to_binding.insert(Self::span_key(&p.span), id);
                    inner_scope.insert(p.name.clone(), id);
                }
                self.resolve_expr(body, &inner_scope, loop_ends);
            }
            ExprKind::Unary { expr: e, .. }
            | ExprKind::Field { base: e, .. }
            | ExprKind::Await(e)
            | ExprKind::Try(e) => self.resolve_expr(e, scope, loop_ends),
            ExprKind::Binary { lhs, rhs, .. }
            | ExprKind::Index {
                base: lhs,
                index: rhs,
            }
            | ExprKind::ArrayRepeat {
                elem: lhs,
                count: rhs,
            } => {
                self.resolve_expr(lhs, scope, loop_ends);
                self.resolve_expr(rhs, scope, loop_ends);
            }
            ExprKind::Tuple(es) | ExprKind::Array(es) => {
                for e in es {
                    self.resolve_expr(e, scope, loop_ends);
                }
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                self.resolve_expr(cond, scope, loop_ends);
                self.resolve_block(then_block, scope, loop_ends);
                if let Some(eb) = else_branch {
                    self.resolve_expr(eb, scope, loop_ends);
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.resolve_expr(scrutinee, scope, loop_ends);
                let depth = loop_ends.len();
                for arm in arms {
                    let mut arm_scope = scope.clone();
                    self.bind_pattern(&arm.pattern, &mut arm_scope, depth);
                    match &arm.body {
                        ArmBody::Expr(e) | ArmBody::Fail(e) => {
                            self.resolve_expr(e, &arm_scope, loop_ends);
                        }
                        ArmBody::Return(Some(e)) => {
                            self.resolve_expr(e, &arm_scope, loop_ends);
                        }
                        _ => {}
                    }
                }
            }
            ExprKind::Unsafe(b) | ExprKind::Comptime(b) | ExprKind::Block(b) => {
                self.resolve_block(b, scope, loop_ends);
            }
            _ => {}
        }
    }

    fn build(info: &FnInfo, body: &Block) -> Self {
        let mut table = Self::new();
        let mut scope = HashMap::new();
        for p in &info.params {
            if let Some(ref name) = p.name {
                let id = table.fresh(0);
                scope.insert(name.clone(), id);
                table.param_bindings.push((id, name.clone(), p.ty.clone()));
            }
        }
        table.resolve_block(body, &scope, &[]);
        table
    }

    fn binding_for_expr(&self, span: &Span) -> Option<BindingId> {
        self.span_to_binding.get(&Self::span_key(span)).copied()
    }

    fn binding_for_pat(&self, span: &Span) -> Option<BindingId> {
        self.pat_to_binding.get(&Self::span_key(span)).copied()
    }
}

struct FnState {
    bindings: BindingTable,
    origins: HashMap<BindingId, BTreeSet<Origin>>,
    var_is_view: HashMap<BindingId, bool>,
    var_names: HashMap<BindingId, String>,
    param_ids: BTreeSet<BindingId>,
    /// Closures bound to locals that capture outer views or mutate outer locals
    closure_captures: HashMap<BindingId, Vec<String>>,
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

    fn is_trivial_ty(&self, ty: &Ty) -> bool {
        !ty.is_error() && classify_ty(ty, &self.typed.symbols).form == ValueForm::Trivial
    }

    fn is_mut_view_ty(ty: &Ty) -> bool {
        matches!(ty, Ty::Named { name, .. } if matches!(name.as_str(), "MutRef" | "MutSlice"))
    }

    fn is_ref_wrapper_ty(ty: &Ty) -> bool {
        matches!(ty, Ty::Named { name, .. } if matches!(name.as_str(), "Ref" | "MutRef"))
    }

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

    fn check_items(&mut self, module_id: &str, items: &[Item]) {
        for item in items {
            match &item.kind {
                ItemKind::Fn(f) => {
                    let finfo = if let Some((_, mod_name)) = module_id.rsplit_once("::") {
                        self.typed
                            .symbols
                            .mod_fns
                            .get(&(mod_name.to_string(), f.sig.name.clone()))
                    } else if item.is_pub {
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

    fn check_fn(&mut self, module_id: &str, decl: &FnDecl, info: &FnInfo) {
        let bindings = BindingTable::build(info, &decl.body);
        let mut origins: HashMap<BindingId, BTreeSet<Origin>> = HashMap::new();
        let mut var_is_view: HashMap<BindingId, bool> = HashMap::new();
        let mut var_names: HashMap<BindingId, String> = HashMap::new();
        let mut param_ids: BTreeSet<BindingId> = BTreeSet::new();

        for (id, name, ty) in &bindings.param_bindings {
            param_ids.insert(*id);
            var_names.insert(*id, name.clone());
            let is_v = self.is_view_ty(ty);
            var_is_view.insert(*id, is_v);
            let mut set = BTreeSet::new();
            if is_v {
                set.insert(Origin::ParamContent(*id, name.clone()));
            } else if !self.is_trivial_ty(ty) {
                set.insert(Origin::ParamDirect(*id, name.clone()));
            }
            origins.insert(*id, set);
        }

        let mut state = FnState {
            bindings,
            origins,
            var_is_view,
            var_names,
            param_ids,
            closure_captures: HashMap::new(),
        };

        self.check_block(module_id, &decl.body, &mut state, None);
    }

    fn root_binding(&self, expr: &Expr, state: &FnState) -> Option<(BindingId, String)> {
        match &expr.kind {
            ExprKind::Ident(n) => state
                .bindings
                .binding_for_expr(&expr.span)
                .map(|id| (id, n.clone())),
            ExprKind::SelfRef => state
                .bindings
                .binding_for_expr(&expr.span)
                .map(|id| (id, "self".to_string())),
            ExprKind::Field { base, .. } | ExprKind::Index { base, .. } => {
                self.root_binding(base, state)
            }
            ExprKind::Tuple(elems) if elems.len() == 1 => self.root_binding(&elems[0], state),
            _ => None,
        }
    }

    fn check_mutation_against_live_views(
        &mut self,
        target_id: BindingId,
        target_name: &str,
        mut_span: &Span,
        state: &FnState,
    ) {
        for (view_id, view_origins) in &state.origins {
            if *view_id == target_id {
                continue;
            }
            if !state.var_is_view.get(view_id).copied().unwrap_or(false) {
                continue;
            }
            let used_after =
                state.bindings.last_use.get(view_id).copied().unwrap_or(0) > mut_span.end;
            if !used_after {
                continue;
            }
            let borrows_target = view_origins.iter().any(|o| match o {
                Origin::LocalDirect(id, _)
                | Origin::ParamDirect(id, _)
                | Origin::ViewSelfStorage(id, _) => *id == target_id,
                Origin::ParamContent(_, _) => false,
            });
            if borrows_target {
                let view_name = state
                    .var_names
                    .get(view_id)
                    .cloned()
                    .unwrap_or_else(|| "<view>".into());
                self.diagnostics.push(
                    Diagnostic::error(
                        "E_BORROWED_BY_VIEW",
                        mut_span.clone(),
                        format!(
                            "Cannot mutate `{target_name}` while live view `{view_name}` still borrows from it."
                        ),
                    )
                    .with_context("target", JsonValue::Str(target_name.to_string()))
                    .with_context("view", JsonValue::Str(view_name)),
                );
            }
        }
    }

    fn check_escaping_closure_mutation(
        &mut self,
        target_id: BindingId,
        target_name: &str,
        span: &Span,
        closure_locals: Option<&BTreeSet<BindingId>>,
    ) {
        if let Some(locals) = closure_locals {
            if !locals.contains(&target_id) {
                self.diagnostics.push(Diagnostic::error(
                    "E_ESCAPING_CLOSURE_BORROW",
                    span.clone(),
                    format!(
                        "Escaping closure cannot mutate outer variable `{target_name}` (only `trivial`, `shared`, or moved `owned` values may be captured)."
                    ),
                ));
            }
        }
    }

    fn bind_pattern(
        &self,
        pat: &Pattern,
        ty: &Ty,
        val_origins: &BTreeSet<Origin>,
        val_expr: Option<&Expr>,
        state: &mut FnState,
    ) {
        match &pat.kind {
            PatternKind::Ident(name) if name != "_" && name != "None" => {
                if let Some(id) = state.bindings.binding_for_pat(&pat.span) {
                    state.var_names.insert(id, name.clone());
                    let effective_ty = if ty.is_error() {
                        val_expr.and_then(|e| self.expr_ty(&e.span)).unwrap_or(ty)
                    } else {
                        ty
                    };
                    let is_v = self.is_view_ty(effective_ty);
                    state.var_is_view.insert(id, is_v);
                    if is_v {
                        state.origins.insert(id, val_origins.clone());
                    } else if !self.is_trivial_ty(effective_ty) {
                        let mut own = BTreeSet::new();
                        own.insert(Origin::LocalDirect(id, name.clone()));
                        state.origins.insert(id, own);
                    } else {
                        state.origins.insert(id, BTreeSet::new());
                    }
                }
            }
            PatternKind::Tuple(elems) => {
                if elems.len() == 1 {
                    self.bind_pattern(&elems[0], ty, val_origins, val_expr, state);
                    return;
                }
                let val_elems = val_expr.and_then(|e| match &Self::unwrap_parens(e).kind {
                    ExprKind::Tuple(es) if es.len() == elems.len() => Some(es.as_slice()),
                    _ => None,
                });
                let ty_elems = match ty {
                    Ty::Tuple(ts) if ts.len() == elems.len() => Some(ts.as_slice()),
                    _ => None,
                };
                for (i, p) in elems.iter().enumerate() {
                    let sub_ty = ty_elems.map_or(&Ty::Error, |ts| &ts[i]);
                    let sub_expr = val_elems.map(|es| &es[i]);
                    self.bind_pattern(p, sub_ty, val_origins, sub_expr, state);
                }
            }
            PatternKind::Call { path, args } => {
                if path.len() == 1 && path[0] == "Some" {
                    let inner = match ty {
                        Ty::Named { name, args: targs } if name == "Option" => {
                            targs.first().cloned().unwrap_or(Ty::Error)
                        }
                        _ => Ty::Error,
                    };
                    if let Some(p) = args.first() {
                        self.bind_pattern(p, &inner, val_origins, None, state);
                    }
                } else if path.len() == 1 && (path[0] == "Ok" || path[0] == "Err") {
                    if let Some(p) = args.first() {
                        let inner_ty = if path[0] == "Ok" { ty } else { &Ty::Error };
                        self.bind_pattern(p, inner_ty, val_origins, None, state);
                    }
                } else if path.len() == 2 {
                    let ename = &path[0];
                    let vname = &path[1];
                    if let Some(einfo) = self.typed.symbols.enums.get(ename) {
                        if let Some(payload) = einfo.variants.get(vname) {
                            let mut map = HashMap::new();
                            if let Ty::Named { name, args: targs } = ty {
                                if name == ename {
                                    for (tp, ta) in einfo.type_params.iter().zip(targs.iter()) {
                                        map.insert(tp.clone(), ta.clone());
                                    }
                                }
                            }
                            for (p, pt) in args.iter().zip(payload.iter()) {
                                let inst_pt = pt.subst(&map);
                                self.bind_pattern(p, &inst_pt, val_origins, None, state);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn bind_closure_if_applicable(&self, pat: &Pattern, value: &Expr, state: &mut FnState) {
        if let PatternKind::Ident(name) = &pat.kind {
            if name == "_" || name == "None" {
                return;
            }
            if let Some(id) = state.bindings.binding_for_pat(&pat.span) {
                let unwrapped = Self::unwrap_parens(value);
                match &unwrapped.kind {
                    ExprKind::Closure { params, body } => {
                        let mut param_ids = BTreeSet::new();
                        for p in params {
                            if let Some(pid) = state.bindings.binding_for_pat(&p.span) {
                                param_ids.insert(pid);
                            }
                        }
                        let mut captures = Vec::new();
                        self.collect_closure_forbidden_captures(
                            body,
                            &param_ids,
                            state,
                            &mut captures,
                        );
                        if !captures.is_empty() {
                            state.closure_captures.insert(id, captures);
                        }
                    }
                    ExprKind::Ident(_) => {
                        if let Some(src_id) = state.bindings.binding_for_expr(&unwrapped.span) {
                            if let Some(caps) = state.closure_captures.get(&src_id).cloned() {
                                state.closure_captures.insert(id, caps);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn check_block(
        &mut self,
        module_id: &str,
        block: &Block,
        state: &mut FnState,
        closure_locals: Option<&BTreeSet<BindingId>>,
    ) -> BTreeSet<Origin> {
        let mut tail_origins = BTreeSet::new();
        let len = block.stmts.len();
        for (idx, stmt) in block.stmts.iter().enumerate() {
            let is_last = idx + 1 == len;
            let o = self.check_stmt(module_id, stmt, state, closure_locals);
            if is_last {
                tail_origins = o;
            }
        }
        tail_origins
    }

    fn check_stmt(
        &mut self,
        module_id: &str,
        stmt: &Stmt,
        state: &mut FnState,
        closure_locals: Option<&BTreeSet<BindingId>>,
    ) -> BTreeSet<Origin> {
        match &stmt.kind {
            StmtKind::Let { pattern, value, .. } => {
                let val_origins =
                    self.eval_expr_origins(module_id, value, state, false, closure_locals);
                let val_ty = self.expr_ty(&value.span).cloned().unwrap_or(Ty::Error);
                self.bind_pattern(pattern, &val_ty, &val_origins, Some(value), state);
                self.bind_closure_if_applicable(pattern, value, state);
                BTreeSet::new()
            }
            StmtKind::Return(Some(e)) => {
                let ret_origins = self.eval_expr_origins(module_id, e, state, true, closure_locals);
                let ret_is_view = self.expr_ty(&e.span).is_some_and(|t| self.is_view_ty(t));
                if ret_is_view {
                    for orig in ret_origins {
                        match orig {
                            Origin::LocalDirect(_, local_name) => {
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
                            Origin::ViewSelfStorage(_, param_name) => {
                                self.diagnostics.push(Diagnostic::error(
                                    "E_VIEW_SELF_REF",
                                    e.span.clone(),
                                    format!(
                                        "Cannot return reference to view parameter `{param_name}`'s own storage."
                                    ),
                                ));
                            }
                            Origin::ParamContent(_, _) | Origin::ParamDirect(_, _) => {}
                        }
                    }
                }
                BTreeSet::new()
            }
            StmtKind::Fail(e) => {
                self.eval_expr_origins(module_id, e, state, true, closure_locals);
                BTreeSet::new()
            }
            StmtKind::Assign { target, value } => {
                let val_origins =
                    self.eval_expr_origins(module_id, value, state, false, closure_locals);
                if let Some((root_id, root_name)) = self.root_binding(target, state) {
                    self.check_mutation_against_live_views(
                        root_id,
                        &root_name,
                        &target.span,
                        state,
                    );
                    self.check_escaping_closure_mutation(
                        root_id,
                        &root_name,
                        &target.span,
                        closure_locals,
                    );
                    let unwrapped_target = Self::unwrap_parens(target);
                    if matches!(
                        unwrapped_target.kind,
                        ExprKind::Ident(_) | ExprKind::SelfRef
                    ) {
                        if state.var_is_view.get(&root_id).copied().unwrap_or(false) {
                            state.origins.insert(root_id, val_origins);
                        }
                    } else if state.param_ids.contains(&root_id)
                        && self
                            .expr_ty(&value.span)
                            .is_some_and(|t| self.is_view_ty(t))
                    {
                        let derived_from_same = val_origins.iter().all(|o| match o {
                            Origin::ParamContent(p, _) | Origin::ParamDirect(p, _) => *p == root_id,
                            Origin::LocalDirect(_, _) | Origin::ViewSelfStorage(_, _) => false,
                        });
                        if !val_origins.is_empty() && !derived_from_same {
                            self.diagnostics.push(Diagnostic::error(
                                "E_VIEW_ESCAPE_ASSIGN",
                                stmt.span.clone(),
                                format!(
                                    "Cannot store a view into field of parameter `{root_name}` unless derived from `{root_name}` or `static`."
                                ),
                            ));
                        }
                    } else if self
                        .expr_ty(&value.span)
                        .is_some_and(|t| self.is_view_ty(t))
                        && state.var_is_view.get(&root_id).copied().unwrap_or(false)
                    {
                        // Storing a view into a field of a local view struct propagates its origin
                        state
                            .origins
                            .entry(root_id)
                            .or_default()
                            .extend(val_origins);
                    }
                }
                BTreeSet::new()
            }
            StmtKind::While { cond, body, .. } => {
                self.eval_expr_origins(module_id, cond, state, false, closure_locals);
                self.check_block(module_id, body, state, closure_locals);
                BTreeSet::new()
            }
            StmtKind::For {
                is_inout,
                pattern,
                iter,
                body,
            } => {
                let iter_origins =
                    self.eval_expr_origins(module_id, iter, state, false, closure_locals);
                if *is_inout {
                    if let Some((root_id, root_name)) = self.root_binding(iter, state) {
                        self.check_mutation_against_live_views(
                            root_id, &root_name, &iter.span, state,
                        );
                        self.check_escaping_closure_mutation(
                            root_id,
                            &root_name,
                            &iter.span,
                            closure_locals,
                        );
                    }
                }
                let elem_ty = match self.expr_ty(&iter.span) {
                    Some(Ty::Range(inner)) => (**inner).clone(),
                    Some(Ty::Array(e, _)) => (**e).clone(),
                    Some(Ty::Named { name, args })
                        if matches!(
                            name.as_str(),
                            "Slice" | "MutSlice" | "Vec" | "StaticSlice"
                        ) =>
                    {
                        args.first().cloned().unwrap_or(Ty::Error)
                    }
                    _ => Ty::Error,
                };
                self.bind_pattern(pattern, &elem_ty, &iter_origins, None, state);
                self.check_block(module_id, body, state, closure_locals);
                BTreeSet::new()
            }
            StmtKind::With { bindings, body } => {
                for b in bindings {
                    self.eval_expr_origins(module_id, &b.value, state, false, closure_locals);
                    if b.is_inout {
                        if let Some((root_id, root_name)) = self.root_binding(&b.value, state) {
                            self.check_mutation_against_live_views(
                                root_id,
                                &root_name,
                                &b.value.span,
                                state,
                            );
                            self.check_escaping_closure_mutation(
                                root_id,
                                &root_name,
                                &b.value.span,
                                closure_locals,
                            );
                        }
                    }
                }
                self.check_block(module_id, body, state, closure_locals);
                BTreeSet::new()
            }
            StmtKind::Expr(e) => self.eval_expr_origins(module_id, e, state, false, closure_locals),
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => BTreeSet::new(),
        }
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

    fn eval_expr_origins(
        &mut self,
        module_id: &str,
        expr: &Expr,
        state: &mut FnState,
        escaping_context: bool,
        closure_locals: Option<&BTreeSet<BindingId>>,
    ) -> BTreeSet<Origin> {
        // `static str` / `StrLit` have empty origin (trivial, storable anywhere)
        if matches!(
            self.expr_ty(&expr.span),
            Some(Ty::Prim(PrimTy::StaticStr)) | Some(Ty::StrLit)
        ) {
            return BTreeSet::new();
        }

        match &expr.kind {
            ExprKind::Ident(_) | ExprKind::SelfRef => {
                if self
                    .expr_ty(&expr.span)
                    .is_some_and(|t| self.is_trivial_ty(t))
                {
                    return BTreeSet::new();
                }
                let Some(id) = state.bindings.binding_for_expr(&expr.span) else {
                    return BTreeSet::new();
                };
                if escaping_context {
                    if let Some(caps) = state.closure_captures.get(&id).cloned() {
                        for fv in caps {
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
                state.origins.get(&id).cloned().unwrap_or_default()
            }
            ExprKind::Field { base, .. } => {
                let base_origins =
                    self.eval_expr_origins(module_id, base, state, false, closure_locals);
                let base_ty = self.expr_ty(&base.span);
                let field_is_view = self.expr_ty(&expr.span).is_some_and(|t| self.is_view_ty(t));
                let base_is_non_ref_view =
                    base_ty.is_some_and(|t| self.is_view_ty(t) && !Self::is_ref_wrapper_ty(t));

                if base_is_non_ref_view && !field_is_view {
                    // Accessing a non-view field of a `view` value refers to that view's own storage
                    if let Some((root_id, root_name)) = self.root_binding(base, state) {
                        let mut own = BTreeSet::new();
                        if state.param_ids.contains(&root_id) {
                            own.insert(Origin::ViewSelfStorage(root_id, root_name));
                        } else {
                            own.insert(Origin::LocalDirect(root_id, root_name));
                        }
                        return own;
                    }
                    return BTreeSet::new();
                }

                if self
                    .expr_ty(&expr.span)
                    .is_some_and(|t| self.is_trivial_ty(t))
                {
                    return BTreeSet::new();
                }
                base_origins
            }
            ExprKind::Call { callee, args } => {
                let is_ctor = self.is_value_ctor(callee);
                let finfo = if is_ctor {
                    None
                } else {
                    self.resolve_callee(module_id, callee)
                };
                let ret_ty = self.expr_ty(&expr.span);
                let ret_is_mut_view = ret_ty.is_some_and(Self::is_mut_view_ty);
                let ret_is_view = ret_ty.is_some_and(|t| self.is_view_ty(t));
                let mut derived = BTreeSet::new();

                // Check receiver if method/field call on a typed receiver expression
                if let ExprKind::Field { base, .. } = &callee.kind {
                    if self.expr_ty(&base.span).is_some() {
                        let recv_is_mut = finfo
                            .and_then(|f| f.params.first())
                            .is_some_and(|p| p.is_self && p.mode == ParamMode::Inout);
                        if recv_is_mut {
                            if let Some((root_id, root_name)) = self.root_binding(base, state) {
                                self.check_mutation_against_live_views(
                                    root_id, &root_name, &base.span, state,
                                );
                                self.check_escaping_closure_mutation(
                                    root_id,
                                    &root_name,
                                    &base.span,
                                    closure_locals,
                                );
                            }
                        }
                        let recv_origins =
                            self.eval_expr_origins(module_id, base, state, false, closure_locals);
                        if ret_is_view {
                            if ret_is_mut_view {
                                if let Some((root_id, root_name)) = self.root_binding(base, state) {
                                    let base_is_mut_slice_or_ref =
                                        self.expr_ty(&base.span).is_some_and(Self::is_mut_view_ty);
                                    let root_is_view =
                                        state.var_is_view.get(&root_id).copied().unwrap_or(false);
                                    if base_is_mut_slice_or_ref {
                                        derived.extend(recv_origins);
                                        if state.param_ids.contains(&root_id) {
                                            derived.insert(Origin::ParamDirect(root_id, root_name));
                                        } else {
                                            derived.insert(Origin::LocalDirect(root_id, root_name));
                                        }
                                    } else if root_is_view {
                                        if state.param_ids.contains(&root_id) {
                                            derived.insert(Origin::ViewSelfStorage(
                                                root_id, root_name,
                                            ));
                                        } else {
                                            derived.insert(Origin::LocalDirect(root_id, root_name));
                                        }
                                    } else if state.param_ids.contains(&root_id) {
                                        derived.insert(Origin::ParamDirect(root_id, root_name));
                                    } else {
                                        derived.insert(Origin::LocalDirect(root_id, root_name));
                                    }
                                }
                            } else {
                                // Content-Origin Derivation Rule (§4.4 #2):
                                // If receiver is itself a view, `recv_origins` is already its content origin.
                                derived.extend(recv_origins);
                            }
                        }
                    }
                } else if !is_ctor {
                    self.eval_expr_origins(module_id, callee, state, false, closure_locals);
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
                    let mode = matched_mode.unwrap_or(if arg.is_inout {
                        ParamMode::Inout
                    } else {
                        ParamMode::Borrow
                    });
                    let arg_escaping = mode == ParamMode::Take || (is_ctor && !ret_is_view);

                    if arg.is_inout || mode == ParamMode::Inout {
                        if let Some((root_id, root_name)) = self.root_binding(&arg.value, state) {
                            self.check_mutation_against_live_views(
                                root_id, &root_name, &arg.span, state,
                            );
                            self.check_escaping_closure_mutation(
                                root_id,
                                &root_name,
                                &arg.span,
                                closure_locals,
                            );
                        }
                    }
                    let arg_origins = self.eval_expr_origins(
                        module_id,
                        &arg.value,
                        state,
                        arg_escaping,
                        closure_locals,
                    );
                    if ret_is_view
                        && mode != ParamMode::Take
                        && !self
                            .expr_ty(&arg.value.span)
                            .is_some_and(|t| self.is_trivial_ty(t))
                    {
                        derived.extend(arg_origins);
                    }
                }

                // Returning a Ref<T> derived from a non-view field of a view param is E_VIEW_SELF_REF
                if escaping_context && ret_is_view && derived.is_empty() {
                    if let ExprKind::Field { base, .. } = &callee.kind {
                        if let Some((root_id, root_name)) = self.root_binding(base, state) {
                            if state.param_ids.contains(&root_id)
                                && state.var_is_view.get(&root_id).copied().unwrap_or(false)
                                && self
                                    .expr_ty(&base.span)
                                    .is_some_and(|t| !self.is_view_ty(t))
                            {
                                derived.insert(Origin::ViewSelfStorage(root_id, root_name));
                            }
                        }
                    }
                }

                derived
            }
            ExprKind::Closure { params, body } => {
                let mut inner_locals = closure_locals.cloned().unwrap_or_default();
                let mut param_ids = BTreeSet::new();
                for p in params {
                    if let Some(pid) = state.bindings.binding_for_pat(&p.span) {
                        param_ids.insert(pid);
                        inner_locals.insert(pid);
                        state.var_names.insert(pid, p.name.clone());
                        state.var_is_view.insert(pid, false);
                    }
                }
                if escaping_context {
                    let mut captures = Vec::new();
                    self.collect_closure_forbidden_captures(body, &param_ids, state, &mut captures);
                    for fv in captures {
                        self.diagnostics.push(Diagnostic::error(
                            "E_ESCAPING_CLOSURE_BORROW",
                            expr.span.clone(),
                            format!(
                                "Escaping closure cannot capture view variable `{fv}` (only `trivial`, `shared`, or moved `owned` values may be captured)."
                            ),
                        ));
                    }
                    // Record locals declared inside this escaping closure so nested statements don't flag them
                    Self::collect_inner_declared_bindings(body, &state.bindings, &mut inner_locals);
                    self.eval_expr_origins(module_id, body, state, false, Some(&inner_locals));
                } else {
                    self.eval_expr_origins(module_id, body, state, false, closure_locals);
                }
                BTreeSet::new()
            }
            ExprKind::Tuple(es) | ExprKind::Array(es) => {
                let mut all = BTreeSet::new();
                for e in es {
                    all.extend(self.eval_expr_origins(
                        module_id,
                        e,
                        state,
                        escaping_context,
                        closure_locals,
                    ));
                }
                all
            }
            ExprKind::Unary { expr: e, .. } | ExprKind::Await(e) | ExprKind::Try(e) => {
                self.eval_expr_origins(module_id, e, state, escaping_context, closure_locals)
            }
            ExprKind::Index { base, index } => {
                self.eval_expr_origins(module_id, index, state, false, closure_locals);
                self.eval_expr_origins(module_id, base, state, false, closure_locals)
            }
            ExprKind::ArrayRepeat { elem, count } => {
                self.eval_expr_origins(module_id, count, state, false, closure_locals);
                self.eval_expr_origins(module_id, elem, state, escaping_context, closure_locals)
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                self.eval_expr_origins(module_id, lhs, state, false, closure_locals);
                self.eval_expr_origins(module_id, rhs, state, false, closure_locals);
                BTreeSet::new()
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                self.eval_expr_origins(module_id, cond, state, false, closure_locals);
                let mut all = self.check_block(module_id, then_block, state, closure_locals);
                if let Some(eb) = else_branch {
                    all.extend(self.eval_expr_origins(
                        module_id,
                        eb,
                        state,
                        escaping_context,
                        closure_locals,
                    ));
                }
                all
            }
            ExprKind::Match { scrutinee, arms } => {
                let scrut_origins =
                    self.eval_expr_origins(module_id, scrutinee, state, false, closure_locals);
                let scrut_ty = self.expr_ty(&scrutinee.span).cloned().unwrap_or(Ty::Error);
                let mut all = BTreeSet::new();
                for arm in arms {
                    self.bind_pattern(&arm.pattern, &scrut_ty, &scrut_origins, None, state);
                    match &arm.body {
                        ArmBody::Expr(e) => {
                            all.extend(self.eval_expr_origins(
                                module_id,
                                e,
                                state,
                                escaping_context,
                                closure_locals,
                            ));
                        }
                        ArmBody::Fail(e) => {
                            self.eval_expr_origins(module_id, e, state, true, closure_locals);
                        }
                        ArmBody::Return(Some(e)) => {
                            let ret_origins =
                                self.eval_expr_origins(module_id, e, state, true, closure_locals);
                            if self.expr_ty(&e.span).is_some_and(|t| self.is_view_ty(t)) {
                                for orig in ret_origins {
                                    match orig {
                                        Origin::LocalDirect(_, local_name) => {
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
                                        Origin::ViewSelfStorage(_, param_name) => {
                                            self.diagnostics.push(Diagnostic::error(
                                                "E_VIEW_SELF_REF",
                                                e.span.clone(),
                                                format!(
                                                    "Cannot return reference to view parameter `{param_name}`'s own storage."
                                                ),
                                            ));
                                        }
                                        Origin::ParamContent(_, _) | Origin::ParamDirect(_, _) => {}
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
                all
            }
            ExprKind::Unsafe(b) | ExprKind::Comptime(b) | ExprKind::Block(b) => {
                self.check_block(module_id, b, state, closure_locals)
            }
            _ => BTreeSet::new(),
        }
    }

    fn collect_pattern_bindings(
        pat: &Pattern,
        bindings: &BindingTable,
        out: &mut BTreeSet<BindingId>,
    ) {
        match &pat.kind {
            PatternKind::Ident(_) => {
                if let Some(id) = bindings.binding_for_pat(&pat.span) {
                    out.insert(id);
                }
            }
            PatternKind::Tuple(elems) => {
                for p in elems {
                    Self::collect_pattern_bindings(p, bindings, out);
                }
            }
            PatternKind::Call { args, .. } => {
                for p in args {
                    Self::collect_pattern_bindings(p, bindings, out);
                }
            }
            _ => {}
        }
    }

    fn collect_inner_declared_bindings(
        expr: &Expr,
        bindings: &BindingTable,
        out: &mut BTreeSet<BindingId>,
    ) {
        match &expr.kind {
            ExprKind::Call { callee, args } => {
                Self::collect_inner_declared_bindings(callee, bindings, out);
                for a in args {
                    Self::collect_inner_declared_bindings(&a.value, bindings, out);
                }
            }
            ExprKind::Unary { expr: e, .. }
            | ExprKind::Field { base: e, .. }
            | ExprKind::Await(e)
            | ExprKind::Try(e) => Self::collect_inner_declared_bindings(e, bindings, out),
            ExprKind::Binary { lhs, rhs, .. }
            | ExprKind::Index {
                base: lhs,
                index: rhs,
            }
            | ExprKind::ArrayRepeat {
                elem: lhs,
                count: rhs,
            } => {
                Self::collect_inner_declared_bindings(lhs, bindings, out);
                Self::collect_inner_declared_bindings(rhs, bindings, out);
            }
            ExprKind::Tuple(es) | ExprKind::Array(es) => {
                for e in es {
                    Self::collect_inner_declared_bindings(e, bindings, out);
                }
            }
            ExprKind::Closure { params, body } => {
                for p in params {
                    if let Some(id) = bindings.binding_for_pat(&p.span) {
                        out.insert(id);
                    }
                }
                Self::collect_inner_declared_bindings(body, bindings, out);
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                Self::collect_inner_declared_bindings(cond, bindings, out);
                Self::collect_inner_declared_block(then_block, bindings, out);
                if let Some(eb) = else_branch {
                    Self::collect_inner_declared_bindings(eb, bindings, out);
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                Self::collect_inner_declared_bindings(scrutinee, bindings, out);
                for arm in arms {
                    Self::collect_pattern_bindings(&arm.pattern, bindings, out);
                    match &arm.body {
                        ArmBody::Expr(e) | ArmBody::Fail(e) => {
                            Self::collect_inner_declared_bindings(e, bindings, out);
                        }
                        ArmBody::Return(Some(e)) => {
                            Self::collect_inner_declared_bindings(e, bindings, out);
                        }
                        _ => {}
                    }
                }
            }
            ExprKind::Unsafe(b) | ExprKind::Comptime(b) | ExprKind::Block(b) => {
                Self::collect_inner_declared_block(b, bindings, out);
            }
            _ => {}
        }
    }

    fn collect_inner_declared_block(
        block: &Block,
        bindings: &BindingTable,
        out: &mut BTreeSet<BindingId>,
    ) {
        for s in &block.stmts {
            match &s.kind {
                StmtKind::Let { pattern, value, .. } => {
                    Self::collect_inner_declared_bindings(value, bindings, out);
                    Self::collect_pattern_bindings(pattern, bindings, out);
                }
                StmtKind::For {
                    pattern,
                    iter,
                    body,
                    ..
                } => {
                    Self::collect_inner_declared_bindings(iter, bindings, out);
                    Self::collect_pattern_bindings(pattern, bindings, out);
                    Self::collect_inner_declared_block(body, bindings, out);
                }
                StmtKind::While { cond, body, .. } => {
                    Self::collect_inner_declared_bindings(cond, bindings, out);
                    Self::collect_inner_declared_block(body, bindings, out);
                }
                StmtKind::With { bindings: ws, body } => {
                    for b in ws {
                        Self::collect_inner_declared_bindings(&b.value, bindings, out);
                    }
                    Self::collect_inner_declared_block(body, bindings, out);
                }
                StmtKind::Assign { target, value } => {
                    Self::collect_inner_declared_bindings(target, bindings, out);
                    Self::collect_inner_declared_bindings(value, bindings, out);
                }
                StmtKind::Return(Some(e)) | StmtKind::Fail(e) | StmtKind::Expr(e) => {
                    Self::collect_inner_declared_bindings(e, bindings, out);
                }
                StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            }
        }
    }

    fn collect_closure_forbidden_captures(
        &self,
        body: &Expr,
        closure_params: &BTreeSet<BindingId>,
        state: &FnState,
        out: &mut Vec<String>,
    ) {
        let mut inner_declared = closure_params.clone();
        Self::collect_inner_declared_bindings(body, &state.bindings, &mut inner_declared);
        let mut seen = BTreeSet::new();
        self.visit_closure_expr_captures(body, &inner_declared, state, &mut seen, out);
    }

    fn visit_closure_expr_captures(
        &self,
        expr: &Expr,
        inner_declared: &BTreeSet<BindingId>,
        state: &FnState,
        seen: &mut BTreeSet<BindingId>,
        out: &mut Vec<String>,
    ) {
        match &expr.kind {
            ExprKind::Ident(n) => {
                if let Some(id) = state.bindings.binding_for_expr(&expr.span) {
                    if !inner_declared.contains(&id)
                        && state.var_is_view.get(&id).copied().unwrap_or(false)
                        && seen.insert(id)
                    {
                        out.push(n.clone());
                    }
                }
            }
            ExprKind::SelfRef => {
                if let Some(id) = state.bindings.binding_for_expr(&expr.span) {
                    if !inner_declared.contains(&id)
                        && state.var_is_view.get(&id).copied().unwrap_or(false)
                        && seen.insert(id)
                    {
                        out.push("self".into());
                    }
                }
            }
            ExprKind::Call { callee, args } => {
                self.visit_closure_expr_captures(callee, inner_declared, state, seen, out);
                for a in args {
                    self.visit_closure_expr_captures(&a.value, inner_declared, state, seen, out);
                }
            }
            ExprKind::Unary { expr: e, .. }
            | ExprKind::Field { base: e, .. }
            | ExprKind::Await(e)
            | ExprKind::Try(e)
            | ExprKind::Closure { body: e, .. } => {
                self.visit_closure_expr_captures(e, inner_declared, state, seen, out);
            }
            ExprKind::Binary { lhs, rhs, .. }
            | ExprKind::Index {
                base: lhs,
                index: rhs,
            }
            | ExprKind::ArrayRepeat {
                elem: lhs,
                count: rhs,
            } => {
                self.visit_closure_expr_captures(lhs, inner_declared, state, seen, out);
                self.visit_closure_expr_captures(rhs, inner_declared, state, seen, out);
            }
            ExprKind::Tuple(es) | ExprKind::Array(es) => {
                for e in es {
                    self.visit_closure_expr_captures(e, inner_declared, state, seen, out);
                }
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                self.visit_closure_expr_captures(cond, inner_declared, state, seen, out);
                self.visit_closure_block_captures(then_block, inner_declared, state, seen, out);
                if let Some(eb) = else_branch {
                    self.visit_closure_expr_captures(eb, inner_declared, state, seen, out);
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.visit_closure_expr_captures(scrutinee, inner_declared, state, seen, out);
                for arm in arms {
                    match &arm.body {
                        ArmBody::Expr(e) | ArmBody::Fail(e) => {
                            self.visit_closure_expr_captures(e, inner_declared, state, seen, out);
                        }
                        ArmBody::Return(Some(e)) => {
                            self.visit_closure_expr_captures(e, inner_declared, state, seen, out);
                        }
                        _ => {}
                    }
                }
            }
            ExprKind::Unsafe(b) | ExprKind::Comptime(b) | ExprKind::Block(b) => {
                self.visit_closure_block_captures(b, inner_declared, state, seen, out);
            }
            _ => {}
        }
    }

    fn visit_closure_block_captures(
        &self,
        block: &Block,
        inner_declared: &BTreeSet<BindingId>,
        state: &FnState,
        seen: &mut BTreeSet<BindingId>,
        out: &mut Vec<String>,
    ) {
        for s in &block.stmts {
            match &s.kind {
                StmtKind::Let { value, .. } | StmtKind::Fail(value) | StmtKind::Expr(value) => {
                    self.visit_closure_expr_captures(value, inner_declared, state, seen, out);
                }
                StmtKind::Return(Some(e)) => {
                    self.visit_closure_expr_captures(e, inner_declared, state, seen, out);
                }
                StmtKind::While { cond, body, .. } => {
                    self.visit_closure_expr_captures(cond, inner_declared, state, seen, out);
                    self.visit_closure_block_captures(body, inner_declared, state, seen, out);
                }
                StmtKind::For { iter, body, .. } => {
                    self.visit_closure_expr_captures(iter, inner_declared, state, seen, out);
                    self.visit_closure_block_captures(body, inner_declared, state, seen, out);
                }
                StmtKind::With { bindings, body } => {
                    for b in bindings {
                        self.visit_closure_expr_captures(
                            &b.value,
                            inner_declared,
                            state,
                            seen,
                            out,
                        );
                    }
                    self.visit_closure_block_captures(body, inner_declared, state, seen, out);
                }
                StmtKind::Assign { target, value } => {
                    self.visit_closure_expr_captures(target, inner_declared, state, seen, out);
                    self.visit_closure_expr_captures(value, inner_declared, state, seen, out);
                }
                StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            }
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

    #[test]
    fn rejects_view_self_ref_and_allows_mut_view_from_inout_param_and_blocks_double_mut_view() {
        let bad_self_ref = r#"
pub view struct BufView {
    pub items: Vec<u64>,
}
pub fn escape_self_storage(b: BufView) -> Slice<u64> {
    return b.items.as_slice()
}
pub fn escape_self_storage_via_local(b: BufView) -> Slice<u64> {
    let sl = b.items.as_slice()
    return sl
}
"#;
        let diags = run_views(bad_self_ref);
        let self_ref_count = diags.iter().filter(|d| d.code == "E_VIEW_SELF_REF").count();
        assert_eq!(self_ref_count, 2, "{diags:#?}");

        let ok_mut_param = r#"
pub fn first_mut(inout v: Vec<u64>) -> MutRef<u64> {
    return v.at_mut(0)
}
"#;
        assert!(run_views(ok_mut_param).is_empty());

        let bad_double_mut = r#"
pub fn double_mut(inout v: Vec<u64>) -> u64 {
    let mut ms = v.as_mut_slice()
    let m1 = ms.at_mut(0)
    let m2 = ms.at_mut(1)
    let a = m1
    let b = m2
    return 0
}
"#;
        let diags = run_views(bad_double_mut);
        assert!(
            diags.iter().any(|d| d.code == "E_BORROWED_BY_VIEW"),
            "{diags:#?}"
        );
    }

    #[test]
    fn handles_named_args_inline_mods_parentheses_and_shadowing() {
        let ok_cases = r#"
pub fn pair_take(take cb: fn() -> usize, label: str) -> str {
    return label
}
pub fn ok_named(s: str) -> str {
    return pair_take(label: s, cb: || 42)
}
pub fn ok_shadow_nll() -> usize uses [Alloc] {
    let mut v: Vec<u64> = Vec.new()
    let sl = v.as_slice()
    let n = sl.len()
    v.push(1)
    let sl: usize = 99
    return n + sl
}
pub fn ok_shadow_inner_vec() -> usize uses [Alloc] {
    let v: Vec<u64> = Vec.new()
    let sl = v.as_slice()
    if true {
        let mut v: Vec<u64> = Vec.new()
        v.push(1)
    }
    return sl.len()
}
pub fn ok_for_match_shadow(input: str, xs: Slice<u64>) -> usize {
    let mut lx = Lexer.new(input)
    for lx in xs {
        let _ = lx
    }
    match lx.next() {
        Some(lx) => return lx.text.len(),
        None => return 0,
    }
}
pub view struct Lexer {
    src: str,
}
pub view struct Word {
    pub text: str,
}
impl Lexer {
    pub fn new(src: str) -> Lexer { return Lexer(src: src) }
    pub fn next(inout self) -> Option<Word> { return Some(Word(text: self.src)) }
}
"#;
        let diags = run_views(ok_cases);
        assert!(diags.is_empty(), "{diags:#?}");

        let bad_cases = r#"
pub fn pair_take(take cb: fn() -> usize, label: str) {}
pub fn bad_named_reordered(s: str) {
    pair_take(label: s, cb: || s.len())
}
pub fn bad_paren_mut() -> usize uses [Alloc] {
    let mut v: Vec<u64> = Vec.new()
    let sl = (v).as_slice()
    (v).push(1)
    return sl.len()
}
mod inner {
    pub fn inner_escape() -> str uses [Alloc] {
        let s: String = String.new()
        return (s.as_str())
    }
}
pub fn bad_match_escape() -> str uses [Alloc] {
    let s: String = String.new()
    let opt: Option<str> = Some(s.as_str())
    match opt {
        Some(w) => return w,
        None => return "",
    }
}
"#;
        let diags = run_views(bad_cases);
        let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
        assert!(
            codes.contains(&"E_ESCAPING_CLOSURE_BORROW"),
            "missing E_ESCAPING_CLOSURE_BORROW in {codes:?}"
        );
        assert!(
            codes.contains(&"E_BORROWED_BY_VIEW"),
            "missing E_BORROWED_BY_VIEW in {codes:?}"
        );
        assert!(
            codes
                .iter()
                .filter(|&&c| c == "E_VIEW_ESCAPES_LOCAL")
                .count()
                >= 2,
            "expected >=2 E_VIEW_ESCAPES_LOCAL in {codes:?}"
        );
    }

    #[test]
    fn enforces_view_escape_assign_closure_mutation_and_loop_liveness() {
        let ok_assign = r#"
pub view struct BoxStr {
    pub text: str,
}
pub fn set_static_or_self(inout b: BoxStr) {
    b.text = "literal"
    b.text = b.text.trim()
}
pub fn ok_local_closure_mut() -> usize {
    let mut x: usize = 0
    let f: fn(usize) -> usize = |n| {
        let mut y = n
        y = y + 1
        return y
    }
    x = f(1)
    return x
}
"#;
        let ok_diags = run_views(ok_assign);
        assert!(ok_diags.is_empty(), "{ok_diags:#?}");

        let bad = r#"
pub view struct BoxStr {
    pub text: str,
}
pub fn bad_assign_other(inout b: BoxStr, other: str) {
    b.text = other
}
pub fn store_cb(take cb: fn() -> usize) {}
pub fn bad_closure_mut() -> usize {
    let mut x: usize = 0
    store_cb(|| {
        x = x + 1
        return x
    })
    return x
}
pub fn bad_indirect_closure_view(s: str) {
    let f = || s.len()
    store_cb(f)
}
pub fn bad_loop_borrow(inout v: Vec<u64>) -> usize uses [Alloc] {
    let sl = v.as_slice()
    let mut i: usize = 0
    while i < 2 {
        let _n = sl.len()
        v.push(1)
        i = i + 1
    }
    return i
}
"#;
        let diags = run_views(bad);
        let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
        assert!(
            codes.contains(&"E_VIEW_ESCAPE_ASSIGN"),
            "missing E_VIEW_ESCAPE_ASSIGN in {codes:?}"
        );
        assert_eq!(
            codes
                .iter()
                .filter(|&&c| c == "E_ESCAPING_CLOSURE_BORROW")
                .count(),
            2,
            "expected 2 E_ESCAPING_CLOSURE_BORROW in {codes:?}"
        );
        assert!(
            codes.contains(&"E_BORROWED_BY_VIEW"),
            "missing E_BORROWED_BY_VIEW in {codes:?}"
        );
    }
}

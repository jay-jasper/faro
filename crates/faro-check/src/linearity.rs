use crate::caps::CapAnalysis;
use faro_diag::{Diagnostic, JsonValue, Span};
use faro_syntax::ast::*;
use faro_types::symbols::{type_head_name, FnInfo};
use faro_types::ty::{PrimTy, Ty, ValueForm};
use faro_types::value_form::classify_ty;
use faro_types::TypeCheckOutput;
use std::collections::{BTreeMap, BTreeSet, HashMap};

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
        checker.check_items(module_id, &file.items);
    }
    checker.diagnostics
}

#[derive(Debug, Clone)]
struct BindingState {
    name: String,
    ty: Ty,
    is_unique: bool,
    decl_span: Span,
    consumed: bool,
}

#[derive(Debug, Clone)]
struct ScopeState {
    bindings: Vec<BindingState>,
    scopes: Vec<BTreeMap<String, usize>>,
    block_decls: Vec<Vec<usize>>,
    loop_depths: Vec<usize>,
}

impl ScopeState {
    fn new() -> Self {
        Self {
            bindings: Vec::new(),
            scopes: vec![BTreeMap::new()],
            block_decls: vec![Vec::new()],
            loop_depths: Vec::new(),
        }
    }

    fn push_block(&mut self) {
        self.scopes.push(BTreeMap::new());
        self.block_decls.push(Vec::new());
    }

    fn pop_block(&mut self) -> Vec<usize> {
        self.scopes.pop();
        self.block_decls.pop().unwrap_or_default()
    }

    fn bind(&mut self, name: String, ty: Ty, is_unique: bool, decl_span: Span) {
        let id = self.bindings.len();
        let bindable = name != "_" && name != "None";
        self.bindings.push(BindingState {
            name: name.clone(),
            ty,
            is_unique,
            decl_span,
            consumed: false,
        });
        if bindable {
            if let Some(scope) = self.scopes.last_mut() {
                scope.insert(name, id);
            }
        }
        if let Some(decls) = self.block_decls.last_mut() {
            decls.push(id);
        }
    }

    fn lookup(&self, name: &str) -> Option<usize> {
        for scope in self.scopes.iter().rev() {
            if let Some(&id) = scope.get(name) {
                return Some(id);
            }
        }
        None
    }

    fn mark_consumed(&mut self, name: &str) {
        if let Some(id) = self.lookup(name) {
            if self.bindings[id].is_unique {
                self.bindings[id].consumed = true;
            }
        }
    }

    fn live_unconsumed_ids_forward(&self) -> Vec<usize> {
        let mut out = Vec::new();
        for decls in &self.block_decls {
            for &id in decls {
                let b = &self.bindings[id];
                if b.is_unique && !b.consumed {
                    out.push(id);
                }
            }
        }
        out
    }

    fn live_unconsumed_ids_reverse(&self) -> Vec<usize> {
        let mut out = Vec::new();
        for decls in self.block_decls.iter().rev() {
            for &id in decls.iter().rev() {
                let b = &self.bindings[id];
                if b.is_unique && !b.consumed {
                    out.push(id);
                }
            }
        }
        out
    }

    fn loop_local_unconsumed_ids(&self) -> Vec<usize> {
        let Some(&depth) = self.loop_depths.last() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for decls in self.block_decls.iter().skip(depth) {
            for &id in decls {
                let b = &self.bindings[id];
                if b.is_unique && !b.consumed {
                    out.push(id);
                }
            }
        }
        out
    }

    fn join_from(&mut self, surviving: &[ScopeState]) {
        if surviving.is_empty() {
            return;
        }
        if surviving.len() == 1 {
            *self = surviving[0].clone();
            return;
        }
        for (id, b) in self.bindings.iter_mut().enumerate() {
            if b.is_unique {
                b.consumed = surviving
                    .iter()
                    .all(|s| s.bindings.get(id).is_some_and(|sb| sb.consumed));
            }
        }
    }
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

    fn expr_errors(&self, span: &Span) -> Option<&'a BTreeSet<String>> {
        self.typed
            .expr_errors
            .get(&(span.file.clone(), span.start, span.end))
    }

    fn is_unique_ty(&self, ty: &Ty) -> bool {
        classify_ty(ty, &self.typed.symbols).form == ValueForm::Unique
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

    fn is_place_expr(expr: &Expr) -> bool {
        matches!(
            Self::unwrap_parens(expr).kind,
            ExprKind::Ident(_)
                | ExprKind::SelfRef
                | ExprKind::Field { .. }
                | ExprKind::Index { .. }
        )
    }

    fn check_items(&mut self, module_id: &str, items: &[Item]) {
        for item in items {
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
                        let key = (
                            module_id.to_string(),
                            format!("{recv_name}.{}", m.func.sig.name),
                        );
                        let mut avail = self
                            .caps
                            .fn_available_caps
                            .get(&key)
                            .cloned()
                            .unwrap_or_default();
                        avail.extend(minfo.cap_params.iter().cloned());
                        let is_discard_fn = m.func.sig.name == "discard";
                        if is_discard_fn {
                            let is_unique_recv = self
                                .typed
                                .symbols
                                .structs
                                .get(&recv_name)
                                .is_some_and(|s| s.modifier == StructMod::Unique)
                                || minfo
                                    .params
                                    .first()
                                    .is_some_and(|p| p.is_self && p.mode == ParamMode::Take);
                            let has_async = avail.contains("Async")
                                || minfo.uses.iter().any(|u| {
                                    u == "Async"
                                        || self
                                            .typed
                                            .symbols
                                            .expand_cap_alias(u)
                                            .iter()
                                            .any(|c| c == "Async")
                                });
                            if is_unique_recv && (!minfo.ret.errors.is_empty() || has_async) {
                                self.diagnostics.push(Diagnostic::error(
                                    "E_DISCARD_INVALID",
                                    m.func.sig.span.clone(),
                                    "`fn discard(take self)` must not fail (`! E`) or declare `Async`.",
                                ));
                            }
                        }
                        self.check_fn(module_id, &m.func, minfo, &avail, is_discard_fn);
                    }
                }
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
                    let Some(info) = finfo else { continue };
                    let key = (module_id.to_string(), f.sig.name.clone());
                    let mut avail = self
                        .caps
                        .fn_available_caps
                        .get(&key)
                        .cloned()
                        .unwrap_or_default();
                    avail.extend(info.cap_params.iter().cloned());
                    self.check_fn(module_id, f, info, &avail, false);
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

    fn check_fn(
        &mut self,
        module_id: &str,
        decl: &FnDecl,
        info: &FnInfo,
        avail_caps: &BTreeSet<String>,
        is_discard_fn: bool,
    ) {
        let mut state = ScopeState::new();
        for p in &info.params {
            if let Some(ref name) = p.name {
                let is_unique = p.mode == ParamMode::Take
                    && self.is_unique_ty(&p.ty)
                    && !(is_discard_fn && p.is_self);
                state.bind(name.clone(), p.ty.clone(), is_unique, decl.sig.span.clone());
            }
        }

        let tail_returns_value =
            info.ret.ty != Ty::Prim(PrimTy::Unit) && info.ret.ty != Ty::Prim(PrimTy::Never);
        let diverged = self.check_block_inner(
            module_id,
            &decl.body,
            &mut state,
            avail_caps,
            tail_returns_value,
            false,
        );
        if !diverged {
            let unconsumed = state.live_unconsumed_ids_forward();
            self.report_unconsumed_ids(&state, &unconsumed, &decl.body.span);
        }
    }

    fn report_unconsumed_ids(&mut self, state: &ScopeState, ids: &[usize], exit_span: &Span) {
        for &id in ids {
            let entry = &state.bindings[id];
            if entry.is_unique && !entry.consumed {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E_UNIQUE_NOT_CONSUMED",
                        entry.decl_span.clone(),
                        format!(
                            "Linear `unique` binding `{}` (`{}`) must be explicitly consumed before normal exit (byte {}).",
                            entry.name,
                            entry.ty.display(),
                            exit_span.end
                        ),
                    )
                    .with_context("binding", JsonValue::Str(entry.name.clone())),
                );
            }
        }
    }

    fn collect_discard_caps_for_ty(&self, ty: &Ty, out: &mut Vec<String>) {
        if let Some(head) = type_head_name(ty) {
            if let Some(discard_fn) = self.typed.symbols.lookup_method(&head, "discard") {
                for u in &discard_fn.uses {
                    for exp in self.typed.symbols.expand_cap_alias(u) {
                        out.push(exp);
                    }
                }
                return;
            }
        }
        match ty {
            Ty::Tuple(elems) => {
                for e in elems {
                    self.collect_discard_caps_for_ty(e, out);
                }
            }
            Ty::Array(elem, _) => self.collect_discard_caps_for_ty(elem, out),
            Ty::Named { args, .. } => {
                for a in args {
                    self.collect_discard_caps_for_ty(a, out);
                }
            }
            _ => {}
        }
    }

    fn check_discard_caps(
        &mut self,
        state: &ScopeState,
        fail_span: &Span,
        avail_caps: &BTreeSet<String>,
    ) {
        for id in state.live_unconsumed_ids_reverse() {
            let entry = &state.bindings[id];
            let mut req_caps = Vec::new();
            self.collect_discard_caps_for_ty(&entry.ty, &mut req_caps);
            for exp in req_caps {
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

    /// Returns `true` if control flow diverges (never reaches the end of the block normally).
    fn check_block(
        &mut self,
        module_id: &str,
        block: &Block,
        state: &mut ScopeState,
        avail_caps: &BTreeSet<String>,
        tail_consuming: bool,
    ) -> bool {
        self.check_block_inner(module_id, block, state, avail_caps, tail_consuming, true)
    }

    fn check_block_inner(
        &mut self,
        module_id: &str,
        block: &Block,
        state: &mut ScopeState,
        avail_caps: &BTreeSet<String>,
        tail_consuming: bool,
        push_scope: bool,
    ) -> bool {
        if push_scope {
            state.push_block();
        }
        let mut diverged = false;
        let len = block.stmts.len();
        for (idx, stmt) in block.stmts.iter().enumerate() {
            if diverged {
                break;
            }
            let is_tail = tail_consuming && idx + 1 == len;
            diverged = self.check_stmt(module_id, stmt, state, avail_caps, is_tail);
        }
        if push_scope {
            let local_ids = state.pop_block();
            if !diverged {
                self.report_unconsumed_ids(state, &local_ids, &block.span);
            }
        }
        diverged
    }

    fn block_has_break(block: &Block) -> bool {
        block.stmts.iter().any(|stmt| match &stmt.kind {
            StmtKind::Break => true,
            StmtKind::With { body, .. } => Self::block_has_break(body),
            StmtKind::Expr(e) => Self::expr_has_break(e),
            _ => false,
        })
    }

    fn expr_has_break(expr: &Expr) -> bool {
        match &Self::unwrap_parens(expr).kind {
            ExprKind::If {
                then_block,
                else_branch,
                ..
            } => {
                Self::block_has_break(then_block)
                    || else_branch.as_deref().is_some_and(Self::expr_has_break)
            }
            ExprKind::Match { arms, .. } => arms.iter().any(|arm| match &arm.body {
                ArmBody::Break => true,
                ArmBody::Expr(e) => Self::expr_has_break(e),
                _ => false,
            }),
            ExprKind::Block(b) | ExprKind::Unsafe(b) | ExprKind::Comptime(b) => {
                Self::block_has_break(b)
            }
            _ => false,
        }
    }

    fn bind_let_pattern(&self, pat: &Pattern, ty: &Ty, state: &mut ScopeState) {
        match &pat.kind {
            PatternKind::Ident(name) => {
                if name == "None" {
                    return;
                }
                let is_unique = self.is_unique_ty(ty);
                state.bind(name.clone(), ty.clone(), is_unique, pat.span.clone());
            }
            PatternKind::Tuple(elems) => match elems.len() {
                0 => {}
                1 => self.bind_let_pattern(&elems[0], ty, state),
                _ => {
                    if let Ty::Tuple(tys) = ty {
                        for (p, t) in elems.iter().zip(tys.iter()) {
                            self.bind_let_pattern(p, t, state);
                        }
                    } else {
                        for p in elems {
                            self.bind_let_pattern(p, &Ty::Error, state);
                        }
                    }
                }
            },
            _ => {}
        }
    }

    fn bind_non_unique_pattern(&self, pat: &Pattern, state: &mut ScopeState) {
        match &pat.kind {
            PatternKind::Ident(name) if name != "_" && name != "None" => {
                state.bind(name.clone(), Ty::Error, false, pat.span.clone());
            }
            PatternKind::Tuple(elems) | PatternKind::Call { args: elems, .. } => {
                for p in elems {
                    self.bind_non_unique_pattern(p, state);
                }
            }
            _ => {}
        }
    }

    fn bind_match_pattern(
        &self,
        pat: &Pattern,
        scrut_ty: &Ty,
        scrut_errs: &BTreeSet<String>,
        state: &mut ScopeState,
    ) -> bool {
        match &pat.kind {
            PatternKind::Ident(name) => {
                if name == "None" || name == "_" {
                    return false;
                }
                let is_unique = scrut_errs.is_empty() && self.is_unique_ty(scrut_ty);
                state.bind(name.clone(), scrut_ty.clone(), is_unique, pat.span.clone());
                is_unique
            }
            PatternKind::Tuple(elems) => match elems.len() {
                0 => false,
                1 => self.bind_match_pattern(&elems[0], scrut_ty, scrut_errs, state),
                _ => {
                    let mut any_unique = false;
                    if let Ty::Tuple(tys) = scrut_ty {
                        for (p, t) in elems.iter().zip(tys.iter()) {
                            any_unique |= self.bind_match_pattern(p, t, scrut_errs, state);
                        }
                    } else {
                        for p in elems {
                            self.bind_non_unique_pattern(p, state);
                        }
                    }
                    any_unique
                }
            },
            PatternKind::Call { path, args } => {
                if path.len() == 1 && path[0] == "Some" {
                    let inner = match scrut_ty {
                        Ty::Named { name, args: targs } if name == "Option" => {
                            targs.first().cloned().unwrap_or(Ty::Error)
                        }
                        _ => Ty::Error,
                    };
                    if let Some(p) = args.first() {
                        return self.bind_match_pattern(p, &inner, &BTreeSet::new(), state);
                    }
                    false
                } else if path.len() == 1 && path[0] == "Ok" {
                    if let Some(p) = args.first() {
                        return self.bind_match_pattern(p, scrut_ty, &BTreeSet::new(), state);
                    }
                    false
                } else if path.len() == 1 && path[0] == "Err" {
                    if let Some(p) = args.first() {
                        self.bind_non_unique_pattern(p, state);
                    }
                    false
                } else if path.len() == 2 {
                    let ename = &path[0];
                    let vname = &path[1];
                    let mut any_unique = false;
                    if let Some(einfo) = self.typed.symbols.enums.get(ename) {
                        if let Some(payload) = einfo.variants.get(vname) {
                            let mut map = HashMap::<String, Ty>::new();
                            if let Ty::Named { name, args: targs } = scrut_ty {
                                if name == ename {
                                    for (tp, ta) in einfo.type_params.iter().zip(targs.iter()) {
                                        map.insert(tp.clone(), ta.clone());
                                    }
                                }
                            }
                            for (p, pt) in args.iter().zip(payload.iter()) {
                                let inst_pt = pt.subst(&map);
                                any_unique |=
                                    self.bind_match_pattern(p, &inst_pt, &BTreeSet::new(), state);
                            }
                            return any_unique;
                        }
                    }
                    for p in args {
                        self.bind_non_unique_pattern(p, state);
                    }
                    false
                } else {
                    for p in args {
                        self.bind_non_unique_pattern(p, state);
                    }
                    false
                }
            }
            _ => false,
        }
    }

    fn pattern_binds_unique(
        &self,
        pat: &Pattern,
        scrut_ty: &Ty,
        scrut_errs: &BTreeSet<String>,
    ) -> bool {
        match &pat.kind {
            PatternKind::Ident(name) => {
                name != "None"
                    && name != "_"
                    && scrut_errs.is_empty()
                    && self.is_unique_ty(scrut_ty)
            }
            PatternKind::Tuple(elems) => match elems.len() {
                0 => false,
                1 => self.pattern_binds_unique(&elems[0], scrut_ty, scrut_errs),
                _ => match scrut_ty {
                    Ty::Tuple(tys) => elems
                        .iter()
                        .zip(tys.iter())
                        .any(|(p, t)| self.pattern_binds_unique(p, t, scrut_errs)),
                    _ => false,
                },
            },
            PatternKind::Call { path, args } => {
                if path.len() == 1 && path[0] == "Some" {
                    let inner = match scrut_ty {
                        Ty::Named { name, args: targs } if name == "Option" => {
                            targs.first().cloned().unwrap_or(Ty::Error)
                        }
                        _ => Ty::Error,
                    };
                    args.first()
                        .is_some_and(|p| self.pattern_binds_unique(p, &inner, &BTreeSet::new()))
                } else if path.len() == 1 && path[0] == "Ok" {
                    args.first()
                        .is_some_and(|p| self.pattern_binds_unique(p, scrut_ty, &BTreeSet::new()))
                } else if path.len() == 2 {
                    let ename = &path[0];
                    let vname = &path[1];
                    if let Some(einfo) = self.typed.symbols.enums.get(ename) {
                        if let Some(payload) = einfo.variants.get(vname) {
                            let mut map = HashMap::<String, Ty>::new();
                            if let Ty::Named { name, args: targs } = scrut_ty {
                                if name == ename {
                                    for (tp, ta) in einfo.type_params.iter().zip(targs.iter()) {
                                        map.insert(tp.clone(), ta.clone());
                                    }
                                }
                            }
                            return args.iter().zip(payload.iter()).any(|(p, pt)| {
                                let inst_pt = pt.subst(&map);
                                self.pattern_binds_unique(p, &inst_pt, &BTreeSet::new())
                            });
                        }
                    }
                    false
                } else {
                    false
                }
            }
            _ => false,
        }
    }

    fn check_stmt(
        &mut self,
        module_id: &str,
        stmt: &Stmt,
        state: &mut ScopeState,
        avail_caps: &BTreeSet<String>,
        tail_consuming: bool,
    ) -> bool {
        match &stmt.kind {
            StmtKind::Let { pattern, value, .. } => {
                let div = self.consume_in_expr(module_id, value, true, state, avail_caps);
                if let Some(ty) = self.expr_ty(&value.span) {
                    self.bind_let_pattern(pattern, ty, state);
                } else {
                    self.bind_non_unique_pattern(pattern, state);
                }
                div
            }
            StmtKind::Return(opt_e) => {
                let div = if let Some(e) = opt_e {
                    self.consume_in_expr(module_id, e, true, state, avail_caps)
                } else {
                    false
                };
                if !div {
                    let unconsumed = state.live_unconsumed_ids_forward();
                    self.report_unconsumed_ids(state, &unconsumed, &stmt.span);
                }
                true
            }
            StmtKind::Fail(e) => {
                let div = self.consume_in_expr(module_id, e, true, state, avail_caps);
                if !div {
                    self.check_discard_caps(state, &stmt.span, avail_caps);
                }
                true
            }
            StmtKind::Break | StmtKind::Continue => {
                let loop_local = state.loop_local_unconsumed_ids();
                self.report_unconsumed_ids(state, &loop_local, &stmt.span);
                true
            }
            StmtKind::While { cond, body, .. } => {
                if self.consume_in_expr(module_id, cond, false, state, avail_caps) {
                    return true;
                }
                let infinite = matches!(Self::unwrap_parens(cond).kind, ExprKind::Bool(true))
                    && !Self::block_has_break(body);
                let mut body_state = state.clone();
                body_state.loop_depths.push(body_state.block_decls.len());
                self.check_block(module_id, body, &mut body_state, avail_caps, false);
                infinite
            }
            StmtKind::For {
                pattern,
                iter,
                body,
                ..
            } => {
                if self.consume_in_expr(module_id, iter, false, state, avail_caps) {
                    return true;
                }
                let mut body_state = state.clone();
                body_state.loop_depths.push(body_state.block_decls.len());
                body_state.push_block();
                self.bind_non_unique_pattern(pattern, &mut body_state);
                self.check_block(module_id, body, &mut body_state, avail_caps, false);
                body_state.pop_block();
                false
            }
            StmtKind::With { bindings, body } => {
                let mut body_caps = avail_caps.clone();
                for b in bindings {
                    if self.consume_in_expr(module_id, &b.value, false, state, avail_caps) {
                        return true;
                    }
                    body_caps.insert(b.cap_name.clone());
                }
                self.check_block(module_id, body, state, &body_caps, tail_consuming)
            }
            StmtKind::Assign { target, value } => {
                if self.consume_in_expr(module_id, value, true, state, avail_caps) {
                    return true;
                }
                let unwrapped = Self::unwrap_parens(target);
                let target_name = match &unwrapped.kind {
                    ExprKind::Ident(name) => Some(name.as_str()),
                    ExprKind::SelfRef => Some("self"),
                    _ => None,
                };
                if let Some(name) = target_name {
                    if let Some(id) = state.lookup(name) {
                        let entry = &mut state.bindings[id];
                        if entry.is_unique {
                            if !entry.consumed {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_UNIQUE_NOT_CONSUMED",
                                        target.span.clone(),
                                        format!(
                                            "Cannot overwrite unconsumed `unique` binding `{name}`."
                                        ),
                                    )
                                    .with_context("binding", JsonValue::Str(name.to_string())),
                                );
                            }
                            entry.consumed = false;
                            entry.decl_span = target.span.clone();
                        }
                    }
                    false
                } else {
                    self.consume_in_expr(module_id, target, false, state, avail_caps)
                }
            }
            StmtKind::Expr(e) => {
                let div = self.consume_in_expr(module_id, e, tail_consuming, state, avail_caps);
                if !div
                    && !tail_consuming
                    && !Self::is_place_expr(e)
                    && self.expr_ty(&e.span).is_some_and(|t| self.is_unique_ty(t))
                {
                    self.diagnostics.push(Diagnostic::error(
                        "E_UNIQUE_NOT_CONSUMED",
                        e.span.clone(),
                        "Temporary `unique` value must be bound or consumed, not discarded.",
                    ));
                }
                div
            }
        }
    }

    fn is_value_ctor(&self, callee: &Expr) -> bool {
        let callee = Self::unwrap_parens(callee);
        match &callee.kind {
            ExprKind::Ident(name) => {
                self.expr_ty(&callee.span).is_none()
                    && (self.typed.symbols.structs.contains_key(name)
                        || matches!(name.as_str(), "Some" | "Ok" | "Err"))
            }
            ExprKind::Field { base, field } => {
                let base_unwrapped = Self::unwrap_parens(base);
                self.expr_ty(&base.span).is_none()
                    && self.expr_ty(&base_unwrapped.span).is_none()
                    && matches!(
                        &base_unwrapped.kind,
                        ExprKind::Ident(e)
                            if self
                                .typed
                                .symbols
                                .enums
                                .get(e)
                                .is_some_and(|info| info.variants.contains_key(field))
                    )
            }
            _ => false,
        }
    }

    fn resolve_callee(&self, module_id: &str, callee: &Expr) -> Option<&'a FnInfo> {
        let callee = Self::unwrap_parens(callee);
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
                let base_unwrapped = Self::unwrap_parens(base);
                if self.expr_ty(&base.span).is_none()
                    && self.expr_ty(&base_unwrapped.span).is_none()
                {
                    if let ExprKind::Ident(head) = &base_unwrapped.kind {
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
        state: &mut ScopeState,
        avail_caps: &BTreeSet<String>,
    ) -> bool {
        match &expr.kind {
            ExprKind::Ident(name) => {
                if consuming {
                    state.mark_consumed(name);
                }
                false
            }
            ExprKind::SelfRef => {
                if consuming {
                    state.mark_consumed("self");
                }
                false
            }
            ExprKind::Try(inner) => {
                let div = self.consume_in_expr(module_id, inner, consuming, state, avail_caps);
                if !div {
                    self.check_discard_caps(state, &expr.span, avail_caps);
                }
                div
            }
            ExprKind::Call { callee, args } => {
                let callee_unwrapped = Self::unwrap_parens(callee);
                if self.is_value_ctor(callee_unwrapped) {
                    for a in args {
                        if self.consume_in_expr(module_id, &a.value, true, state, avail_caps) {
                            return true;
                        }
                    }
                    return false;
                }
                let finfo = self.resolve_callee(module_id, callee_unwrapped);
                if let ExprKind::Field { base, .. } = &callee_unwrapped.kind {
                    let base_unwrapped = Self::unwrap_parens(base);
                    if self.expr_ty(&base.span).is_some()
                        || self.expr_ty(&base_unwrapped.span).is_some()
                    {
                        let take_self = finfo
                            .and_then(|f| f.params.first())
                            .is_some_and(|p| p.is_self && p.mode == ParamMode::Take);
                        if self.consume_in_expr(module_id, base, take_self, state, avail_caps) {
                            return true;
                        }
                    }
                } else if !matches!(callee_unwrapped.kind, ExprKind::Ident(_))
                    && self.consume_in_expr(module_id, callee, false, state, avail_caps)
                {
                    return true;
                }

                let param_modes: Vec<(Option<&str>, ParamMode)> = if let Some(f) = finfo {
                    f.params
                        .iter()
                        .filter(|p| !p.is_self)
                        .map(|p| (p.name.as_deref(), p.mode))
                        .collect()
                } else if let Some(Ty::Fn { params, .. }) = self
                    .expr_ty(&callee.span)
                    .or_else(|| self.expr_ty(&callee_unwrapped.span))
                {
                    params.iter().map(|(m, _)| (None, *m)).collect()
                } else {
                    vec![]
                };

                for (i, a) in args.iter().enumerate() {
                    let matched_mode = if let Some(ref name) = a.name {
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
                    let is_take = matched_mode == Some(ParamMode::Take);
                    if self.consume_in_expr(module_id, &a.value, is_take, state, avail_caps) {
                        return true;
                    }
                }
                false
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                if self.consume_in_expr(module_id, cond, false, state, avail_caps) {
                    return true;
                }
                let mut then_state = state.clone();
                let then_div = self.check_block(
                    module_id,
                    then_block,
                    &mut then_state,
                    avail_caps,
                    consuming && else_branch.is_some(),
                );
                let mut else_state = state.clone();
                let else_div = if let Some(eb) = else_branch {
                    self.consume_in_expr(module_id, eb, consuming, &mut else_state, avail_caps)
                } else {
                    false
                };

                if then_div && else_div {
                    return true;
                } else if then_div {
                    *state = else_state;
                } else if else_div {
                    *state = then_state;
                } else {
                    state.join_from(&[then_state, else_state]);
                }
                false
            }
            ExprKind::Match { scrutinee, arms } => {
                let scrut_ty = self.expr_ty(&scrutinee.span).cloned().unwrap_or(Ty::Error);
                let scrut_errs = self
                    .expr_errors(&scrutinee.span)
                    .cloned()
                    .unwrap_or_default();
                let consumes_scrutinee = scrut_errs.is_empty()
                    && self.is_unique_ty(&scrut_ty)
                    && arms
                        .iter()
                        .any(|arm| self.pattern_binds_unique(&arm.pattern, &scrut_ty, &scrut_errs));
                if self.consume_in_expr(module_id, scrutinee, consumes_scrutinee, state, avail_caps)
                {
                    return true;
                }
                let mut surviving: Vec<ScopeState> = Vec::new();
                for arm in arms {
                    let mut arm_state = state.clone();
                    arm_state.push_block();
                    self.bind_match_pattern(&arm.pattern, &scrut_ty, &scrut_errs, &mut arm_state);
                    let div = match &arm.body {
                        ArmBody::Expr(e) => self.consume_in_expr(
                            module_id,
                            e,
                            consuming,
                            &mut arm_state,
                            avail_caps,
                        ),
                        ArmBody::Fail(e) => {
                            let ediv = self.consume_in_expr(
                                module_id,
                                e,
                                true,
                                &mut arm_state,
                                avail_caps,
                            );
                            if !ediv {
                                self.check_discard_caps(&arm_state, &arm.span, avail_caps);
                            }
                            true
                        }
                        ArmBody::Return(opt) => {
                            let ediv = if let Some(e) = opt {
                                self.consume_in_expr(module_id, e, true, &mut arm_state, avail_caps)
                            } else {
                                false
                            };
                            if !ediv {
                                let unconsumed = arm_state.live_unconsumed_ids_forward();
                                self.report_unconsumed_ids(&arm_state, &unconsumed, &arm.span);
                            }
                            true
                        }
                        ArmBody::Break | ArmBody::Continue => {
                            let loop_local = arm_state.loop_local_unconsumed_ids();
                            self.report_unconsumed_ids(&arm_state, &loop_local, &arm.span);
                            true
                        }
                    };
                    let arm_locals = arm_state.pop_block();
                    if !div {
                        self.report_unconsumed_ids(&arm_state, &arm_locals, &arm.span);
                        surviving.push(arm_state);
                    }
                }
                if surviving.is_empty() && !arms.is_empty() {
                    return true;
                }
                state.join_from(&surviving);
                false
            }
            ExprKind::Closure { params, body } => {
                let mut closure_state = ScopeState::new();
                let mut closure_caps = avail_caps.clone();
                let tail_ret_consuming = if let Some(Ty::Fn {
                    params: fn_params,
                    ret,
                    uses,
                }) = self.expr_ty(&expr.span)
                {
                    for u in uses {
                        for exp in self.typed.symbols.expand_cap_alias(u) {
                            closure_caps.insert(exp);
                        }
                    }
                    for (cp, (mode, ty)) in params.iter().zip(fn_params.iter()) {
                        let is_unique = *mode == ParamMode::Take && self.is_unique_ty(ty);
                        closure_state.bind(cp.name.clone(), ty.clone(), is_unique, cp.span.clone());
                    }
                    ret.ty != Ty::Prim(PrimTy::Unit) && ret.ty != Ty::Prim(PrimTy::Never)
                } else {
                    false
                };
                let div = self.consume_in_expr(
                    module_id,
                    body,
                    tail_ret_consuming,
                    &mut closure_state,
                    &closure_caps,
                );
                if !div {
                    let unconsumed = closure_state.live_unconsumed_ids_forward();
                    self.report_unconsumed_ids(&closure_state, &unconsumed, &body.span);
                }
                false
            }
            ExprKind::Unsafe(b) | ExprKind::Comptime(b) | ExprKind::Block(b) => {
                self.check_block(module_id, b, state, avail_caps, consuming)
            }
            ExprKind::Tuple(es) | ExprKind::Array(es) => {
                for e in es {
                    if self.consume_in_expr(module_id, e, consuming, state, avail_caps) {
                        return true;
                    }
                }
                false
            }
            ExprKind::Unary { expr: e, .. }
            | ExprKind::Field { base: e, .. }
            | ExprKind::Await(e) => self.consume_in_expr(module_id, e, false, state, avail_caps),
            ExprKind::Binary { op, lhs, rhs } => {
                if self.consume_in_expr(module_id, lhs, false, state, avail_caps) {
                    return true;
                }
                if matches!(op, BinaryOp::And | BinaryOp::Or) {
                    let mut rhs_state = state.clone();
                    self.consume_in_expr(module_id, rhs, false, &mut rhs_state, avail_caps);
                    false
                } else {
                    self.consume_in_expr(module_id, rhs, false, state, avail_caps)
                }
            }
            ExprKind::Index {
                base: lhs,
                index: rhs,
            }
            | ExprKind::ArrayRepeat {
                elem: lhs,
                count: rhs,
            } => {
                if self.consume_in_expr(module_id, lhs, false, state, avail_caps) {
                    return true;
                }
                self.consume_in_expr(module_id, rhs, false, state, avail_caps)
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
extern "C" {
    fn raw_close(take h: FileHandle)
}
pub fn close(take h: FileHandle) uses [Ffi] { unsafe { raw_close(h) } }
pub fn open() -> FileHandle { return FileHandle(fd: 1) }

pub fn good_paths(should_fail: bool) -> u64 ! IoErr uses [Ffi] {
    let h = open()
    if should_fail {
        fail IoErr.Failed
    }
    close(h)
    return 0
}
"#;
        let ok_diags = run_lin(ok);
        assert!(ok_diags.is_empty(), "{ok_diags:#?}");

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
    fn rejects_invalid_discard_signature_and_allows_all_self_contained_spec_programs() {
        let specs = [
            include_str!("../../../spec/examples/valid/01_ledger_contract.faro"),
            include_str!("../../../spec/examples/valid/02_view_lexer.faro"),
            include_str!("../../../spec/examples/valid/05_systems_static_ffi.faro"),
            include_str!("../../../spec/examples/valid/06_kernel_uart.faro"),
            include_str!("../../../spec/examples/valid/08_ui_counter_view.faro"),
            include_str!("../../../spec/examples/valid/09_verify_find.faro"),
        ];
        for (idx, src) in specs.iter().enumerate() {
            let diags = run_lin(src);
            assert!(diags.is_empty(), "spec #{idx} failed: {diags:#?}");
        }

        let bad_discard_err = r#"
pub enum ErrA { X }
pub unique struct Res { id: u64 }
impl Res {
    pub fn discard(take self) -> () ! ErrA { fail ErrA.X }
}
"#;
        let diags = run_lin(bad_discard_err);
        assert!(
            diags.iter().any(|d| d.code == "E_DISCARD_INVALID"),
            "{diags:#?}"
        );

        let bad_discard_async = r#"
pub unique struct Res { id: u64 }
impl Res {
    pub fn discard(take self) uses [Async] {}
}
"#;
        let diags_async = run_lin(bad_discard_async);
        assert!(
            diags_async.iter().any(|d| d.code == "E_DISCARD_INVALID"),
            "{diags_async:#?}"
        );

        let good_discard = r#"
pub enum ErrA { X }
pub cap Log {
    fn info(msg: str)
}
pub unique struct Res { id: u64 }
impl Res {
    pub fn discard(take self) uses [Log] {
        Log.info("dropping")
    }
}
pub fn fail_with_cap() -> () ! ErrA uses [Log] {
    let r = Res(id: 1)
    fail ErrA.X
}
pub fn fail_missing_cap() -> () ! ErrA {
    let r = Res(id: 1)
    fail ErrA.X
}
"#;
        let diags_good_and_missing = run_lin(good_discard);
        assert_eq!(
            diags_good_and_missing.len(),
            1,
            "{diags_good_and_missing:#?}"
        );
        assert_eq!(diags_good_and_missing[0].code, "E_CAP_MISSING");
    }

    #[test]
    fn checks_try_auto_discard_overwrite_and_branch_mismatches() {
        let src = r#"
pub enum ErrA { X }
pub cap Log {
    fn info(msg: str)
}
pub unique struct Res { id: u64 }
impl Res {
    pub fn discard(take self) uses [Log] {
        Log.info("discard")
    }
}
extern "C" {
    fn raw_drop(take r: Res)
}
pub fn step() -> () ! ErrA { fail ErrA.X }

pub fn try_missing_cap() -> () ! ErrA {
    let r = Res(id: 1)
    step()?
    unsafe { raw_drop(r) }
}

pub fn try_with_cap() -> () ! ErrA uses [Log, Ffi] {
    let r = Res(id: 1)
    step()?
    unsafe { raw_drop(r) }
}

pub fn overwrite_unconsumed() -> () uses [Ffi] {
    let mut r = Res(id: 1)
    r = Res(id: 2)
    unsafe { raw_drop(r) }
}

pub fn overwrite_after_consume() -> () uses [Ffi] {
    let mut r = Res(id: 1)
    unsafe { raw_drop(r) }
    r = Res(id: 2)
    unsafe { raw_drop(r) }
}

pub fn branch_mismatch(c: bool) -> () uses [Ffi] {
    let r = Res(id: 1)
    if c {
        unsafe { raw_drop(r) }
    }
}

pub fn branch_both_consume(c: bool) -> () uses [Ffi] {
    let r = Res(id: 1)
    if c {
        unsafe { raw_drop(r) }
    } else {
        unsafe { raw_drop(r) }
    }
}
"#;
        let diags = run_lin(src);
        let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(
            codes,
            vec![
                "E_CAP_MISSING",
                "E_UNIQUE_NOT_CONSUMED",
                "E_UNIQUE_NOT_CONSUMED"
            ],
            "{diags:#?}"
        );
    }

    #[test]
    fn handles_shadowing_inner_blocks_and_loops() {
        let shadow_and_block = r#"
pub unique struct FdHandle { id: u64 }
extern "C" {
    fn raw_drop(take h: FdHandle)
}
pub fn open() -> FdHandle { return FdHandle(id: 1) }

pub fn inner_block_leak(c: bool) {
    if c {
        let h = open()
    }
}

pub fn inner_shadow_preserves_outer_unconsumed(c: bool) -> () uses [Ffi] {
    let h = open()
    if c {
        let h = open()
        unsafe { raw_drop(h) }
    }
}

pub fn inner_non_unique_shadow_does_not_hide_outer(c: bool) -> () uses [Ffi] {
    let h = open()
    if c {
        let h: u64 = 42
        let _x = h
    }
    unsafe { raw_drop(h) }
}

pub fn same_block_shadow_leaks_first() -> () uses [Ffi] {
    let h = open()
    let h = open()
    unsafe { raw_drop(h) }
}

pub fn shadow_with_self_consumes_outer() -> () uses [Ffi] {
    let h = open()
    let h = h
    unsafe { raw_drop(h) }
}
"#;
        let diags = run_lin(shadow_and_block);
        let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(
            codes,
            vec![
                "E_UNIQUE_NOT_CONSUMED", // inner_block_leak
                "E_UNIQUE_NOT_CONSUMED", // inner_shadow_preserves_outer_unconsumed
                "E_UNIQUE_NOT_CONSUMED", // same_block_shadow_leaks_first
            ],
            "{diags:#?}"
        );

        let loops = r#"
pub unique struct FdHandle { id: u64 }
extern "C" {
    fn raw_drop(take h: FdHandle)
}
pub fn open() -> FdHandle { return FdHandle(id: 1) }

pub fn while_cond_may_skip(c: bool) -> () uses [Ffi] {
    let h = open()
    while c {
        unsafe { raw_drop(h) }
    }
}

pub fn while_true_with_break(c: bool) -> () uses [Ffi] {
    let h = open()
    while true {
        if c { break }
    }
}

pub fn loop_local_leak_on_break(c: bool) -> () uses [Ffi] {
    while c {
        let h = open()
        if c { break }
        unsafe { raw_drop(h) }
    }
}

pub fn infinite_diverges() -> Never {
    let h = open()
    while true {}
}
"#;
        let loop_diags = run_lin(loops);
        let loop_codes: Vec<&str> = loop_diags.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(
            loop_codes,
            vec![
                "E_UNIQUE_NOT_CONSUMED", // while_cond_may_skip
                "E_UNIQUE_NOT_CONSUMED", // while_true_with_break
                "E_UNIQUE_NOT_CONSUMED", // loop_local_leak_on_break
            ],
            "{loop_diags:#?}"
        );
    }

    #[test]
    fn handles_param_modes_named_args_parens_mods_impls_and_closures() {
        let src = r#"
pub unique struct FdHandle { pub id: u64 }
extern "C" {
    fn raw_drop(take h: FdHandle)
}
pub fn open() -> FdHandle { return FdHandle(id: 1) }

pub fn borrow_only(h: FdHandle) -> u64 {
    return h.id
}

pub fn inout_only(inout h: FdHandle) -> u64 {
    return h.id
}

pub fn take_unused(take h: FdHandle) -> u64 {
    return 0
}

pub fn take_second(a: FdHandle, take b: FdHandle) -> u64 uses [Ffi] {
    unsafe { raw_drop(b) }
    return a.id
}

pub fn caller_named_and_parens() -> u64 uses [Ffi] {
    let h1 = open()
    let h2 = open()
    let res = take_second(b: (h2), a: (h1))
    unsafe { raw_drop((h1)) }
    return res
}

pub fn shadow_fn_with_closure(take_second: fn(FdHandle, take FdHandle) -> u64) -> u64 uses [Ffi] {
    let h1 = open()
    let h2 = open()
    let r = take_second(h1, h2)
    unsafe { raw_drop(h1) }
    return r
}

pub mod inner {
    pub fn mod_leak(take h: FdHandle) -> u64 {
        return 0
    }
}

impl FdHandle {
    pub fn consume_self(take self) uses [Ffi] {
        unsafe { raw_drop(self) }
    }
    pub fn forget_self(take self) {}
}

pub fn tail_if_consume(c: bool) -> FdHandle uses [Ffi] {
    let h = open()
    let res = if c { (h) } else {
        unsafe { raw_drop(h) }
        open()
    }
    return res
}

pub fn paren_assign_and_callee() -> () uses [Ffi] {
    let mut h = open()
    (raw_drop)((h))
    (h) = open()
    unsafe { (raw_drop)(h) }
}
"#;
        let diags = run_lin(src);
        let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(
            codes,
            vec![
                "E_UNIQUE_NOT_CONSUMED", // take_unused
                "E_UNIQUE_NOT_CONSUMED", // inner::mod_leak
                "E_UNIQUE_NOT_CONSUMED", // FdHandle::forget_self
            ],
            "{diags:#?}"
        );
    }

    #[test]
    fn handles_match_on_option_unique_and_with_cap_for_discard() {
        let src = r#"
pub enum ErrA { X }
pub cap Log {
    fn info(msg: str)
}
pub unique struct Res { id: u64 }
impl Res {
    pub fn discard(take self) uses [Log] {
        Log.info("discard")
    }
}
extern "C" {
    fn raw_drop(take r: Res)
}

pub fn match_option_consumes(take opt: Option<Res>) -> () uses [Ffi] {
    match opt {
        Some(r) => unsafe { raw_drop(r) },
        None => {},
    }
}

pub fn match_option_wildcard_leaks(take opt: Option<Res>) {
    match opt {
        Some(_) => {},
        None => {},
    }
}

pub fn match_option_unconsumed_arm_binding(take opt: Option<Res>) {
    match opt {
        Some(r) => {},
        None => {},
    }
}

pub fn with_provides_discard_cap(l: Log) -> () ! ErrA {
    with { Log: l } {
        let r = Res(id: 1)
        fail ErrA.X
    }
}
"#;
        let diags = run_lin(src);
        let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(
            codes,
            vec![
                "E_UNIQUE_NOT_CONSUMED", // match_option_wildcard_leaks (opt)
                "E_UNIQUE_NOT_CONSUMED", // match_option_unconsumed_arm_binding (r)
            ],
            "{diags:#?}"
        );
    }
}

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
        current_ret_fn_uses: None,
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

#[derive(Debug, Clone)]
struct ScopedEnv {
    bindings: Vec<BindingState>,
    scopes: Vec<HashMap<String, usize>>,
}

impl ScopedEnv {
    fn new() -> Self {
        Self {
            bindings: Vec::new(),
            scopes: vec![HashMap::new()],
        }
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn bind(&mut self, name: String, state: BindingState) {
        let id = self.bindings.len();
        self.bindings.push(state);
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name, id);
        }
    }

    fn lookup_id(&self, name: &str) -> Option<usize> {
        for scope in self.scopes.iter().rev() {
            if let Some(&id) = scope.get(name) {
                return Some(id);
            }
        }
        None
    }

    fn get(&self, name: &str) -> Option<&BindingState> {
        self.lookup_id(name).map(|id| &self.bindings[id])
    }

    fn get_mut(&mut self, name: &str) -> Option<&mut BindingState> {
        self.lookup_id(name).map(|id| &mut self.bindings[id])
    }

    fn join_from(&mut self, surviving: &[ScopedEnv]) {
        if surviving.is_empty() {
            return;
        }
        for (id, st) in self.bindings.iter_mut().enumerate() {
            st.moved_at = surviving
                .iter()
                .find_map(|s| s.bindings.get(id).and_then(|sb| sb.moved_at.clone()));
        }
    }
}

struct OwnershipChecker<'a> {
    typed: &'a TypeCheckOutput,
    caps: &'a CapAnalysis,
    diagnostics: Vec<Diagnostic>,
    current_ret_fn_uses: Option<BTreeSet<String>>,
}

impl<'a> OwnershipChecker<'a> {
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

    fn form_of(&self, ty: &Ty) -> ValueForm {
        classify_ty(ty, &self.typed.symbols).form
    }

    fn is_mut_view(ty: &Ty) -> bool {
        matches!(ty, Ty::Named { name, .. } if matches!(name.as_str(), "MutRef" | "MutSlice"))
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

    fn expand_uses(&self, uses: &[String]) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for u in uses {
            out.extend(self.typed.symbols.expand_cap_alias(u));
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
                if let Some(alias) = self.typed.symbols.type_aliases.get(&name) {
                    if let Ty::Fn { uses, .. } = &alias.ty {
                        return Some(self.expand_uses(uses));
                    }
                }
                None
            }
            _ => None,
        }
    }

    fn ty_fn_uses(&self, ty: &Ty) -> Option<BTreeSet<String>> {
        match ty {
            Ty::Fn { uses, .. } => Some(self.expand_uses(uses)),
            _ => None,
        }
    }

    fn param_fn_uses(&self, ty: &Ty, cap_params: &[String]) -> Option<BTreeSet<String>> {
        if let Ty::Fn { uses, .. } = ty {
            let concrete: Vec<String> = uses
                .iter()
                .filter(|u| !cap_params.contains(u))
                .cloned()
                .collect();
            if !concrete.is_empty() {
                return Some(self.expand_uses(&concrete));
            }
        }
        None
    }

    fn block_has_break(block: &Block) -> bool {
        block.stmts.iter().any(|stmt| match &stmt.kind {
            StmtKind::Break => true,
            StmtKind::Let { value, .. } | StmtKind::Fail(value) | StmtKind::Expr(value) => {
                Self::expr_has_break(value)
            }
            StmtKind::Return(Some(e)) => Self::expr_has_break(e),
            StmtKind::Assign { target, value } => {
                Self::expr_has_break(target) || Self::expr_has_break(value)
            }
            StmtKind::With { bindings, body } => {
                bindings.iter().any(|b| Self::expr_has_break(&b.value))
                    || Self::block_has_break(body)
            }
            StmtKind::While { cond, .. } => Self::expr_has_break(cond),
            StmtKind::For { iter, .. } => Self::expr_has_break(iter),
            StmtKind::Return(None) | StmtKind::Continue => false,
        })
    }

    fn expr_has_break(expr: &Expr) -> bool {
        match &Self::unwrap_parens(expr).kind {
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                Self::expr_has_break(cond)
                    || Self::block_has_break(then_block)
                    || else_branch.as_deref().is_some_and(Self::expr_has_break)
            }
            ExprKind::Match { scrutinee, arms } => {
                Self::expr_has_break(scrutinee)
                    || arms.iter().any(|arm| match &arm.body {
                        ArmBody::Break => true,
                        ArmBody::Expr(e) | ArmBody::Fail(e) => Self::expr_has_break(e),
                        ArmBody::Return(Some(e)) => Self::expr_has_break(e),
                        ArmBody::Return(None) | ArmBody::Continue => false,
                    })
            }
            ExprKind::Block(b) | ExprKind::Unsafe(b) | ExprKind::Comptime(b) => {
                Self::block_has_break(b)
            }
            ExprKind::Tuple(es) | ExprKind::Array(es) => es.iter().any(Self::expr_has_break),
            ExprKind::ArrayRepeat {
                elem: lhs,
                count: rhs,
            }
            | ExprKind::Binary { lhs, rhs, .. }
            | ExprKind::Index {
                base: lhs,
                index: rhs,
            } => Self::expr_has_break(lhs) || Self::expr_has_break(rhs),
            ExprKind::Unary { expr: e, .. }
            | ExprKind::Field { base: e, .. }
            | ExprKind::Await(e)
            | ExprKind::Try(e) => Self::expr_has_break(e),
            ExprKind::Call { callee, args } => {
                Self::expr_has_break(callee) || args.iter().any(|a| Self::expr_has_break(&a.value))
            }
            ExprKind::Closure { .. } => false,
            _ => false,
        }
    }

    fn check_file(&mut self, module_id: &str, file: &File) {
        self.check_items(module_id, &file.items);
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
                    let trait_name = imp.for_type.as_ref().map(|_| match &imp.target_or_trait {
                        TypeExpr::Named { path, .. } => path.segments.join("."),
                        _ => String::new(),
                    });
                    for m in &imp.methods {
                        let Some(minfo) = self.typed.symbols.lookup_impl_method(
                            trait_name.as_deref(),
                            &recv_name,
                            &m.func.sig.name,
                        ) else {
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

    fn check_fn(&mut self, module_id: &str, decl: &FnDecl, info: &FnInfo, has_alloc: bool) {
        let mut env = ScopedEnv::new();
        for p in &info.params {
            if let Some(ref name) = p.name {
                let form = self.form_of(&p.ty);
                env.bind(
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
        let prev_ret_uses = self.current_ret_fn_uses.take();
        self.current_ret_fn_uses = decl
            .sig
            .ret
            .as_ref()
            .and_then(|r| self.type_expr_fn_uses(&r.ty))
            .or_else(|| self.ty_fn_uses(&info.ret.ty));
        let tail_returns_value =
            info.ret.ty != Ty::Prim(PrimTy::Unit) && info.ret.ty != Ty::Prim(PrimTy::Never);
        let tail_expected_uses = if tail_returns_value {
            self.current_ret_fn_uses.clone()
        } else {
            None
        };
        self.check_block_inner(
            module_id,
            &decl.body,
            &mut env,
            has_alloc,
            None,
            tail_returns_value,
            tail_expected_uses.as_ref(),
            false,
        );
        self.current_ret_fn_uses = prev_ret_uses;
    }

    #[allow(clippy::too_many_arguments)]
    fn check_block(
        &mut self,
        module_id: &str,
        block: &Block,
        env: &mut ScopedEnv,
        has_alloc: bool,
        loop_outer_limit: Option<usize>,
        tail_consuming: bool,
        tail_expected_fn_uses: Option<&BTreeSet<String>>,
    ) -> bool {
        self.check_block_inner(
            module_id,
            block,
            env,
            has_alloc,
            loop_outer_limit,
            tail_consuming,
            tail_expected_fn_uses,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn check_block_inner(
        &mut self,
        module_id: &str,
        block: &Block,
        env: &mut ScopedEnv,
        has_alloc: bool,
        loop_outer_limit: Option<usize>,
        tail_consuming: bool,
        tail_expected_fn_uses: Option<&BTreeSet<String>>,
        push_scope: bool,
    ) -> bool {
        if push_scope {
            env.push_scope();
        }
        let mut diverged = false;
        let len = block.stmts.len();
        for (idx, stmt) in block.stmts.iter().enumerate() {
            if diverged {
                break;
            }
            let is_tail = idx + 1 == len;
            diverged = self.check_stmt(
                module_id,
                stmt,
                env,
                has_alloc,
                loop_outer_limit,
                tail_consuming && is_tail,
                if is_tail { tail_expected_fn_uses } else { None },
            );
        }
        if push_scope {
            env.pop_scope();
        }
        diverged
    }

    #[allow(clippy::too_many_arguments)]
    fn check_stmt(
        &mut self,
        module_id: &str,
        stmt: &Stmt,
        env: &mut ScopedEnv,
        has_alloc: bool,
        loop_outer_limit: Option<usize>,
        tail_consuming: bool,
        tail_expected_fn_uses: Option<&BTreeSet<String>>,
    ) -> bool {
        match &stmt.kind {
            StmtKind::Let {
                is_mut,
                pattern,
                ty,
                value,
            } => {
                let expected = ty.as_ref().and_then(|t| self.type_expr_fn_uses(t));
                let div = self.check_value_move_or_copy(
                    module_id,
                    value,
                    expected.as_ref(),
                    env,
                    has_alloc,
                    loop_outer_limit,
                );
                let val_ty = self.expr_ty(&value.span).cloned().unwrap_or(Ty::Error);
                self.bind_pattern(pattern, &val_ty, *is_mut, Some(stmt.span.clone()), env);
                div
            }
            StmtKind::Return(Some(e)) => {
                let expected = self.current_ret_fn_uses.clone();
                self.check_value_move_or_copy(
                    module_id,
                    e,
                    expected.as_ref(),
                    env,
                    has_alloc,
                    loop_outer_limit,
                );
                true
            }
            StmtKind::Fail(e) => {
                self.check_value_move_or_copy(module_id, e, None, env, has_alloc, loop_outer_limit);
                true
            }
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => true,
            StmtKind::While { cond, body, .. } => {
                let cond_always_true =
                    matches!(Self::unwrap_parens(cond).kind, ExprKind::Bool(true));
                let infinite = cond_always_true && !Self::block_has_break(body);
                if self.check_expr_borrow(module_id, cond, env, has_alloc, loop_outer_limit) {
                    return true;
                }
                let new_outer_limit = Some(env.bindings.len());
                self.check_block(
                    module_id,
                    body,
                    env,
                    has_alloc,
                    new_outer_limit,
                    false,
                    None,
                );
                infinite
            }
            StmtKind::For {
                is_inout,
                pattern,
                iter,
                body,
            } => {
                if *is_inout {
                    self.check_place_mutable(iter, env);
                    if self.check_place_subexprs(module_id, iter, env, has_alloc, loop_outer_limit)
                    {
                        return true;
                    }
                } else if self.check_expr_borrow(module_id, iter, env, has_alloc, loop_outer_limit)
                {
                    return true;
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
                let new_outer_limit = Some(env.bindings.len());
                env.push_scope();
                self.bind_pattern(pattern, &elem_ty, *is_inout, None, env);
                self.check_block(
                    module_id,
                    body,
                    env,
                    has_alloc,
                    new_outer_limit,
                    false,
                    None,
                );
                env.pop_scope();
                false
            }
            StmtKind::With { bindings, body } => {
                let mut inner_alloc = has_alloc;
                for b in bindings {
                    if b.is_inout {
                        self.check_place_mutable(&b.value, env);
                        if self.check_place_subexprs(
                            module_id,
                            &b.value,
                            env,
                            has_alloc,
                            loop_outer_limit,
                        ) {
                            return true;
                        }
                    } else if self.check_expr_borrow(
                        module_id,
                        &b.value,
                        env,
                        has_alloc,
                        loop_outer_limit,
                    ) {
                        return true;
                    }
                    if b.cap_name == "Alloc" {
                        inner_alloc = true;
                    }
                }
                self.check_block(
                    module_id,
                    body,
                    env,
                    inner_alloc,
                    loop_outer_limit,
                    tail_consuming,
                    tail_expected_fn_uses,
                )
            }
            StmtKind::Assign { target, value } => {
                if self.check_value_move_or_copy(
                    module_id,
                    value,
                    None,
                    env,
                    has_alloc,
                    loop_outer_limit,
                ) {
                    return true;
                }
                // Reassigning a whole local variable revives it if previously moved
                if let ExprKind::Ident(name) = &Self::unwrap_parens(target).kind {
                    if let Some(st) = env.get_mut(name) {
                        if !st.is_mut {
                            self.emit_mut_required(name, &target.span, st.let_span.as_ref());
                        }
                        st.moved_at = None;
                    }
                    false
                } else {
                    self.check_place_mutable(target, env);
                    self.check_place_subexprs(module_id, target, env, has_alloc, loop_outer_limit)
                }
            }
            StmtKind::Expr(e) => {
                if tail_consuming {
                    self.check_value_move_or_copy(
                        module_id,
                        e,
                        tail_expected_fn_uses,
                        env,
                        has_alloc,
                        loop_outer_limit,
                    )
                } else {
                    self.check_expr_borrow(module_id, e, env, has_alloc, loop_outer_limit)
                }
            }
        }
    }

    fn bind_pattern(
        &self,
        pat: &Pattern,
        ty: &Ty,
        is_mut: bool,
        let_span: Option<Span>,
        env: &mut ScopedEnv,
    ) {
        match &pat.kind {
            PatternKind::Ident(name) if name != "_" && name != "None" => {
                let form = self.form_of(ty);
                env.bind(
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
                } else {
                    for p in elems {
                        self.bind_pattern(p, &Ty::Error, is_mut, None, env);
                    }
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
        env: &mut ScopedEnv,
    ) {
        match &pat.kind {
            PatternKind::Ident(name) if name != "_" && name != "None" => {
                let ty = if scrut_errs.is_empty() {
                    scrut_ty.clone()
                } else {
                    Ty::Error
                };
                self.bind_pattern(pat, &ty, false, None, env);
            }
            PatternKind::Tuple(elems) => {
                if elems.len() == 1 {
                    self.bind_match_pattern(&elems[0], scrut_ty, scrut_errs, env);
                } else if let Ty::Tuple(tys) = scrut_ty {
                    for (p, t) in elems.iter().zip(tys.iter()) {
                        self.bind_match_pattern(p, t, scrut_errs, env);
                    }
                } else {
                    for p in elems {
                        self.bind_match_pattern(p, &Ty::Error, scrut_errs, env);
                    }
                }
            }
            PatternKind::Call { path, args } => {
                if path.len() == 1 && path[0] == "Some" {
                    let inner = match scrut_ty {
                        Ty::Named { name, args: targs } if name == "Option" => {
                            targs.first().cloned().unwrap_or(Ty::Error)
                        }
                        _ => Ty::Error,
                    };
                    if let Some(p) = args.first() {
                        self.bind_match_pattern(p, &inner, &BTreeSet::new(), env);
                    }
                } else if path.len() == 1 && path[0] == "Ok" {
                    if let Some(p) = args.first() {
                        self.bind_match_pattern(p, scrut_ty, &BTreeSet::new(), env);
                    }
                } else if path.len() == 1 && path[0] == "Err" {
                    if let Some(p) = args.first() {
                        self.bind_match_pattern(p, &Ty::Error, &BTreeSet::new(), env);
                    }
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
                            for (p, pt) in args.iter().zip(payload.iter()) {
                                let inst_pt = pt.subst(&map);
                                self.bind_match_pattern(p, &inst_pt, &BTreeSet::new(), env);
                            }
                            return;
                        }
                    }
                    for p in args {
                        self.bind_match_pattern(p, &Ty::Error, &BTreeSet::new(), env);
                    }
                } else {
                    for p in args {
                        self.bind_match_pattern(p, &Ty::Error, &BTreeSet::new(), env);
                    }
                }
            }
            _ => {}
        }
    }

    fn root_ident_of(expr: &Expr) -> Option<&str> {
        match &Self::unwrap_parens(expr).kind {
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
            // Insert ` mut` right after `let` (3 ASCII bytes at ls.start)
            diag = diag.with_patch(VerifiedPatch {
                title: format!("Make `{name}` mutable (`let mut {name}`)"),
                verified: false,
                blocked_by: None,
                edits: vec![PatchEdit {
                    file: ls.file.clone(),
                    start: ls.start + 3,
                    end: ls.start + 3,
                    replacement: " mut".into(),
                }],
            });
        }
        self.diagnostics.push(diag);
    }

    fn check_place_mutable(&mut self, expr: &Expr, env: &ScopedEnv) {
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

    fn check_place_subexprs(
        &mut self,
        module_id: &str,
        expr: &Expr,
        env: &mut ScopedEnv,
        has_alloc: bool,
        loop_outer_limit: Option<usize>,
    ) -> bool {
        match &Self::unwrap_parens(expr).kind {
            ExprKind::Ident(_) | ExprKind::SelfRef => false,
            ExprKind::Field { base, .. } => {
                self.check_place_subexprs(module_id, base, env, has_alloc, loop_outer_limit)
            }
            ExprKind::Index { base, index } => {
                if self.check_place_subexprs(module_id, base, env, has_alloc, loop_outer_limit) {
                    return true;
                }
                self.check_expr_borrow(module_id, index, env, has_alloc, loop_outer_limit)
            }
            _ => self.check_expr_borrow(module_id, expr, env, has_alloc, loop_outer_limit),
        }
    }

    fn emit_use_after_move(&mut self, name: &str, use_span: &Span, moved_at: &Span) {
        let mut diag = Diagnostic::error(
            "E_USE_AFTER_MOVE",
            use_span.clone(),
            format!(
                "Use of moved value `{name}` (previously moved at byte {}).",
                moved_at.start
            ),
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

    fn check_binding_move_or_copy(
        &mut self,
        name: &str,
        span: &Span,
        env: &mut ScopedEnv,
        has_alloc: bool,
        loop_outer_limit: Option<usize>,
    ) {
        if let Some(id) = env.lookup_id(name) {
            let is_outer_in_loop = loop_outer_limit.is_some_and(|limit| id < limit);
            let st = &mut env.bindings[id];
            if let Some(ref moved) = st.moved_at {
                let moved_clone = moved.clone();
                self.emit_use_after_move(name, span, &moved_clone);
                return;
            }
            match st.form {
                ValueForm::Shared => {
                    if !has_alloc {
                        self.diagnostics.push(Diagnostic::error(
                            "E_SHARED_COPY_NO_ALLOC",
                            span.clone(),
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
                            span.clone(),
                            format!(
                                "Cannot move `{name}` out of a read-only borrow parameter; declare `take {name}` or call `.copy()`."
                            ),
                        ));
                    } else {
                        if is_outer_in_loop {
                            self.diagnostics.push(Diagnostic::error(
                                "E_USE_AFTER_MOVE",
                                span.clone(),
                                format!("Cannot move outer value `{name}` inside a loop body."),
                            ));
                        }
                        st.moved_at = Some(span.clone());
                    }
                }
                ValueForm::View if Self::is_mut_view(&st.ty) => {
                    if is_outer_in_loop {
                        self.diagnostics.push(Diagnostic::error(
                            "E_USE_AFTER_MOVE",
                            span.clone(),
                            format!("Cannot move outer value `{name}` inside a loop body."),
                        ));
                    }
                    st.moved_at = Some(span.clone());
                }
                ValueForm::Trivial | ValueForm::View => {}
            }
        }
    }

    fn check_binding_borrow(&mut self, name: &str, span: &Span, env: &ScopedEnv) {
        if let Some(st) = env.get(name) {
            if let Some(ref moved) = st.moved_at {
                let moved_clone = moved.clone();
                self.emit_use_after_move(name, span, &moved_clone);
            }
        }
    }

    fn check_value_move_or_copy(
        &mut self,
        module_id: &str,
        expr: &Expr,
        expected_fn_uses: Option<&BTreeSet<String>>,
        env: &mut ScopedEnv,
        has_alloc: bool,
        loop_outer_limit: Option<usize>,
    ) -> bool {
        self.check_expr(
            module_id,
            expr,
            true,
            expected_fn_uses,
            env,
            has_alloc,
            loop_outer_limit,
        )
    }

    fn check_expr_borrow(
        &mut self,
        module_id: &str,
        expr: &Expr,
        env: &mut ScopedEnv,
        has_alloc: bool,
        loop_outer_limit: Option<usize>,
    ) -> bool {
        self.check_expr(
            module_id,
            expr,
            false,
            None,
            env,
            has_alloc,
            loop_outer_limit,
        )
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
                        ExprKind::Ident(e) if self.typed.symbols.enums.get(e).is_some_and(|info| info.variants.contains_key(field))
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

    #[allow(clippy::too_many_arguments)]
    fn check_expr(
        &mut self,
        module_id: &str,
        expr: &Expr,
        consuming: bool,
        expected_fn_uses: Option<&BTreeSet<String>>,
        env: &mut ScopedEnv,
        has_alloc: bool,
        loop_outer_limit: Option<usize>,
    ) -> bool {
        match &expr.kind {
            ExprKind::Ident(name) => {
                if consuming {
                    self.check_binding_move_or_copy(
                        name,
                        &expr.span,
                        env,
                        has_alloc,
                        loop_outer_limit,
                    );
                } else {
                    self.check_binding_borrow(name, &expr.span, env);
                }
                false
            }
            ExprKind::SelfRef => {
                if consuming {
                    self.check_binding_move_or_copy(
                        "self",
                        &expr.span,
                        env,
                        has_alloc,
                        loop_outer_limit,
                    );
                } else {
                    self.check_binding_borrow("self", &expr.span, env);
                }
                false
            }
            ExprKind::Index { base, index } => {
                if self.check_expr_borrow(module_id, base, env, has_alloc, loop_outer_limit) {
                    return true;
                }
                if self.check_expr_borrow(module_id, index, env, has_alloc, loop_outer_limit) {
                    return true;
                }
                if consuming {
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
                false
            }
            ExprKind::Call { callee, args } => {
                let callee_unwrapped = Self::unwrap_parens(callee);
                // Struct and enum variant constructors move/copy each argument
                if self.is_value_ctor(callee_unwrapped) {
                    for a in args {
                        if self.check_value_move_or_copy(
                            module_id,
                            &a.value,
                            None,
                            env,
                            has_alloc,
                            loop_outer_limit,
                        ) {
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
                        let recv_mode = finfo
                            .and_then(|f| f.params.first())
                            .filter(|p| p.is_self)
                            .map(|p| p.mode);
                        match recv_mode {
                            Some(ParamMode::Inout) => {
                                self.check_place_mutable(base, env);
                                if self.check_place_subexprs(
                                    module_id,
                                    base,
                                    env,
                                    has_alloc,
                                    loop_outer_limit,
                                ) {
                                    return true;
                                }
                            }
                            Some(ParamMode::Take) => {
                                if self.check_value_move_or_copy(
                                    module_id,
                                    base,
                                    None,
                                    env,
                                    has_alloc,
                                    loop_outer_limit,
                                ) {
                                    return true;
                                }
                            }
                            _ => {
                                if self.check_expr_borrow(
                                    module_id,
                                    base,
                                    env,
                                    has_alloc,
                                    loop_outer_limit,
                                ) {
                                    return true;
                                }
                            }
                        }
                    }
                } else if finfo.is_none()
                    && self.check_expr_borrow(module_id, callee, env, has_alloc, loop_outer_limit)
                {
                    return true;
                }

                type ParamSpec<'b> = (Option<&'b str>, ParamMode, Option<BTreeSet<String>>);
                let param_specs: Vec<ParamSpec<'_>> = if let Some(f) = finfo {
                    f.params
                        .iter()
                        .filter(|p| !p.is_self)
                        .map(|p| {
                            (
                                p.name.as_deref(),
                                p.mode,
                                self.param_fn_uses(&p.ty, &f.cap_params),
                            )
                        })
                        .collect()
                } else if let Some(Ty::Fn { params, .. }) = self
                    .expr_ty(&callee.span)
                    .or_else(|| self.expr_ty(&callee_unwrapped.span))
                {
                    params
                        .iter()
                        .map(|(m, t)| (None, *m, self.param_fn_uses(t, &[])))
                        .collect()
                } else {
                    vec![]
                };

                for (i, arg) in args.iter().enumerate() {
                    let matched = if let Some(ref name) = arg.name {
                        if finfo.is_some() {
                            param_specs
                                .iter()
                                .find(|(pname, _, _)| *pname == Some(name.as_str()))
                        } else {
                            param_specs.get(i)
                        }
                    } else {
                        param_specs.get(i)
                    };
                    let mode = matched.map(|(_, m, _)| *m).unwrap_or(if arg.is_inout {
                        ParamMode::Inout
                    } else {
                        ParamMode::Borrow
                    });
                    let arg_expected = matched.and_then(|(_, _, u)| u.as_ref());
                    match mode {
                        ParamMode::Take => {
                            if self.check_value_move_or_copy(
                                module_id,
                                &arg.value,
                                arg_expected,
                                env,
                                has_alloc,
                                loop_outer_limit,
                            ) {
                                return true;
                            }
                        }
                        ParamMode::Inout => {
                            self.check_place_mutable(&arg.value, env);
                            if self.check_place_subexprs(
                                module_id,
                                &arg.value,
                                env,
                                has_alloc,
                                loop_outer_limit,
                            ) {
                                return true;
                            }
                        }
                        ParamMode::Borrow => {
                            if self.check_expr(
                                module_id,
                                &arg.value,
                                false,
                                arg_expected,
                                env,
                                has_alloc,
                                loop_outer_limit,
                            ) {
                                return true;
                            }
                        }
                    }
                }
                false
            }
            ExprKind::Unary { expr: e, .. }
            | ExprKind::Field { base: e, .. }
            | ExprKind::Await(e)
            | ExprKind::Try(e) => {
                self.check_expr_borrow(module_id, e, env, has_alloc, loop_outer_limit)
            }
            ExprKind::Binary { op, lhs, rhs } => {
                if self.check_expr_borrow(module_id, lhs, env, has_alloc, loop_outer_limit) {
                    return true;
                }
                let rhs_div =
                    self.check_expr_borrow(module_id, rhs, env, has_alloc, loop_outer_limit);
                !matches!(op, BinaryOp::And | BinaryOp::Or) && rhs_div
            }
            ExprKind::ArrayRepeat {
                elem: lhs,
                count: rhs,
            } => {
                if self.check_expr_borrow(module_id, lhs, env, has_alloc, loop_outer_limit) {
                    return true;
                }
                self.check_expr_borrow(module_id, rhs, env, has_alloc, loop_outer_limit)
            }
            ExprKind::Tuple(es) => {
                if es.len() == 1 {
                    return self.check_expr(
                        module_id,
                        &es[0],
                        consuming,
                        expected_fn_uses,
                        env,
                        has_alloc,
                        loop_outer_limit,
                    );
                }
                for e in es {
                    if self.check_value_move_or_copy(
                        module_id,
                        e,
                        None,
                        env,
                        has_alloc,
                        loop_outer_limit,
                    ) {
                        return true;
                    }
                }
                false
            }
            ExprKind::Array(es) => {
                for e in es {
                    if self.check_value_move_or_copy(
                        module_id,
                        e,
                        None,
                        env,
                        has_alloc,
                        loop_outer_limit,
                    ) {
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
                if self.check_expr_borrow(module_id, cond, env, has_alloc, loop_outer_limit) {
                    return true;
                }
                let has_else = else_branch.is_some();
                let mut then_env = env.clone();
                let then_div = self.check_block(
                    module_id,
                    then_block,
                    &mut then_env,
                    has_alloc,
                    loop_outer_limit,
                    consuming && has_else,
                    if has_else { expected_fn_uses } else { None },
                );
                let mut else_env = env.clone();
                let else_div = if let Some(eb) = else_branch {
                    self.check_expr(
                        module_id,
                        eb,
                        consuming,
                        expected_fn_uses,
                        &mut else_env,
                        has_alloc,
                        loop_outer_limit,
                    )
                } else {
                    false
                };
                if then_div && else_div {
                    return true;
                }
                let mut surviving = Vec::new();
                if !then_div {
                    surviving.push(then_env);
                }
                if !else_div {
                    surviving.push(else_env);
                }
                env.join_from(&surviving);
                false
            }
            ExprKind::Match { scrutinee, arms } => {
                if self.check_expr_borrow(module_id, scrutinee, env, has_alloc, loop_outer_limit) {
                    return true;
                }
                let scrut_ty = self.expr_ty(&scrutinee.span).cloned().unwrap_or(Ty::Error);
                let scrut_errs = self
                    .expr_errors(&scrutinee.span)
                    .cloned()
                    .unwrap_or_default();
                let mut surviving = Vec::new();
                for arm in arms {
                    let mut arm_env = env.clone();
                    arm_env.push_scope();
                    self.bind_match_pattern(&arm.pattern, &scrut_ty, &scrut_errs, &mut arm_env);
                    let arm_div = match &arm.body {
                        ArmBody::Expr(e) => self.check_expr(
                            module_id,
                            e,
                            consuming,
                            expected_fn_uses,
                            &mut arm_env,
                            has_alloc,
                            loop_outer_limit,
                        ),
                        ArmBody::Fail(e) => {
                            self.check_value_move_or_copy(
                                module_id,
                                e,
                                None,
                                &mut arm_env,
                                has_alloc,
                                loop_outer_limit,
                            );
                            true
                        }
                        ArmBody::Return(opt) => {
                            if let Some(e) = opt {
                                let ret_uses = self.current_ret_fn_uses.clone();
                                self.check_value_move_or_copy(
                                    module_id,
                                    e,
                                    ret_uses.as_ref(),
                                    &mut arm_env,
                                    has_alloc,
                                    loop_outer_limit,
                                );
                            }
                            true
                        }
                        ArmBody::Break | ArmBody::Continue => true,
                    };
                    arm_env.pop_scope();
                    if !arm_div {
                        surviving.push(arm_env);
                    }
                }
                if surviving.is_empty() && !arms.is_empty() {
                    return true;
                }
                env.join_from(&surviving);
                false
            }
            ExprKind::Unsafe(b) | ExprKind::Comptime(b) | ExprKind::Block(b) => self.check_block(
                module_id,
                b,
                env,
                has_alloc,
                loop_outer_limit,
                consuming,
                expected_fn_uses,
            ),
            ExprKind::Closure { params, body } => {
                let mut closure_caps = BTreeSet::new();
                if let Some(exp_uses) = expected_fn_uses {
                    closure_caps.extend(exp_uses.iter().cloned());
                }
                let mut closure_ret_uses = None;
                let (fn_params, tail_ret_consuming) = if let Some(Ty::Fn {
                    params: fps,
                    ret,
                    uses,
                }) = self.expr_ty(&expr.span)
                {
                    closure_caps.extend(self.expand_uses(uses));
                    closure_ret_uses = self.ty_fn_uses(&ret.ty);
                    (
                        fps.clone(),
                        ret.ty != Ty::Prim(PrimTy::Unit) && ret.ty != Ty::Prim(PrimTy::Never),
                    )
                } else {
                    (vec![], false)
                };
                let closure_has_alloc = has_alloc || closure_caps.contains("Alloc");

                env.push_scope();
                for (idx, cp) in params.iter().enumerate() {
                    let (mode, ty) = fn_params
                        .get(idx)
                        .cloned()
                        .unwrap_or((ParamMode::Borrow, Ty::Error));
                    let form = self.form_of(&ty);
                    env.bind(
                        cp.name.clone(),
                        BindingState {
                            ty,
                            form,
                            is_mut: mode == ParamMode::Inout || mode == ParamMode::Take,
                            is_borrow_param: mode == ParamMode::Borrow,
                            let_span: None,
                            moved_at: None,
                        },
                    );
                }

                let saved_ret_uses = self.current_ret_fn_uses.take();
                self.current_ret_fn_uses = closure_ret_uses.clone();
                self.check_expr(
                    module_id,
                    body,
                    tail_ret_consuming,
                    closure_ret_uses.as_ref(),
                    env,
                    closure_has_alloc,
                    loop_outer_limit,
                );
                self.current_ret_fn_uses = saved_ret_uses;
                env.pop_scope();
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
        assert!(
            diags.iter().any(|d| d.code == "E_USE_AFTER_MOVE"),
            "{diags:#?}"
        );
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

    #[test]
    fn resolves_named_arguments_out_of_order_and_inline_mod_fns() {
        let src = r#"
pub fn pair(first: Vec<u64>, take second: Vec<u64>) -> usize {
    return first.len() + second.len()
}
pub fn bad_named() -> usize uses [Alloc] {
    let a: Vec<u64> = Vec.new()
    let b: Vec<u64> = Vec.new()
    let n = pair(second: b, first: a)
    return n + b.len()
}
mod inner {
    pub fn bad_mod(s: String) -> String {
        let copy_s = s
        return copy_s
    }
    pub fn take_one(take v: Vec<u64>) -> usize { return v.len() }
    pub fn call_sibling() -> usize uses [Alloc] {
        let v: Vec<u64> = Vec.new()
        let n = take_one(v)
        return n + v.len()
    }
}
"#;
        let diags = run_ownership(src);
        let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(
            codes.iter().filter(|&&c| c == "E_USE_AFTER_MOVE").count(),
            2,
            "{diags:#?}"
        );
        assert!(codes.contains(&"E_SHARED_COPY_NO_ALLOC"), "{diags:#?}");
    }

    #[test]
    fn rejects_moving_outer_binding_in_loop_while_allowing_loop_local_move() {
        let bad_while = r#"
pub fn take_vec(take v: Vec<u64>) -> usize { return v.len() }
pub fn bad(cond: bool) uses [Alloc] {
    let v: Vec<u64> = Vec.new()
    while cond {
        let _n = take_vec(v)
    }
}
"#;
        let diags = run_ownership(bad_while);
        assert!(
            diags.iter().any(|d| d.code == "E_USE_AFTER_MOVE"),
            "{diags:#?}"
        );

        let bad_nested_if = r#"
pub fn take_vec(take v: Vec<u64>) -> usize { return v.len() }
pub fn bad_nested(cond: bool) uses [Alloc] {
    let v: Vec<u64> = Vec.new()
    while cond {
        if cond {
            let _n = take_vec(v)
        }
    }
}
"#;
        let diags_nested = run_ownership(bad_nested_if);
        assert!(
            diags_nested.iter().any(|d| d.code == "E_USE_AFTER_MOVE"),
            "{diags_nested:#?}"
        );

        let ok_local = r#"
pub fn take_vec(take v: Vec<u64>) -> usize { return v.len() }
pub fn good(cond: bool) uses [Alloc] {
    while cond {
        let inner: Vec<u64> = Vec.new()
        let _n = take_vec(inner)
    }
}
"#;
        assert!(run_ownership(ok_local).is_empty());
    }

    #[test]
    fn checks_self_moves_and_shared_copies() {
        let src = r#"
pub struct Boxed { items: Vec<u64> }
pub fn take_boxed(take b: Boxed) -> usize { return b.items.len() }
impl Boxed {
    pub fn bad_borrow_move(self) -> usize {
        return take_boxed(self)
    }
    pub fn bad_double_take(take self) -> usize {
        let a = take_boxed(self)
        return a + take_boxed(self)
    }
}
pub struct SharedBox { val: String }
impl SharedBox {
    pub fn bad_shared_copy(self) -> usize {
        let _copy_self = self
        return 0
    }
}
"#;
        let diags = run_ownership(src);
        let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_MOVE_FROM_BORROW"), "{diags:#?}");
        assert!(codes.contains(&"E_USE_AFTER_MOVE"), "{diags:#?}");
        assert!(codes.contains(&"E_SHARED_COPY_NO_ALLOC"), "{diags:#?}");
    }

    #[test]
    fn moves_values_in_enum_constructors_and_array_literals() {
        let opt_bad = r#"
pub fn bad_some() -> usize uses [Alloc] {
    let v: Vec<u64> = Vec.new()
    let _o = Some(v)
    return v.len()
}
"#;
        let diags_opt = run_ownership(opt_bad);
        assert!(
            diags_opt.iter().any(|d| d.code == "E_USE_AFTER_MOVE"),
            "{diags_opt:#?}"
        );

        let enum_bad = r#"
pub enum Wrap {
    Item(Vec<u64>),
}
pub fn bad_enum() -> usize uses [Alloc] {
    let v: Vec<u64> = Vec.new()
    let _w = Wrap.Item(v)
    return v.len()
}
"#;
        let diags_enum = run_ownership(enum_bad);
        assert!(
            diags_enum.iter().any(|d| d.code == "E_USE_AFTER_MOVE"),
            "{diags_enum:#?}"
        );

        let arr_bad = r#"
pub fn bad_arr() -> usize uses [Alloc] {
    let v: Vec<u64> = Vec.new()
    let _arr = [v]
    return v.len()
}
"#;
        let diags_arr = run_ownership(arr_bad);
        assert!(
            diags_arr.iter().any(|d| d.code == "E_USE_AFTER_MOVE"),
            "{diags_arr:#?}"
        );
    }

    #[test]
    fn excludes_diverging_branches_and_loops_from_move_join() {
        let ok = r#"
pub unique struct ResHandle { pub fd: u64 }
pub fn close(take h: ResHandle) {}
pub fn process(done: bool) {
    let h = ResHandle(fd: 1)
    if done {
        close(h)
        return
    }
    close(h)
}
pub fn match_diverge(opt: Option<u64>) {
    let h = ResHandle(fd: 2)
    match opt {
        Some(_) => {
            close(h)
            return
        }
        None => {}
    }
    close(h)
}
pub fn all_diverge_if(cond: bool) {
    let h = ResHandle(fd: 3)
    if cond {
        close(h)
        return
    } else {
        close(h)
        return
    }
    close(h)
}
pub fn infinite_loop_diverges() {
    let h = ResHandle(fd: 4)
    while true {
        let inner = ResHandle(fd: 5)
        close(inner)
    }
    close(h)
}
"#;
        let diags = run_ownership(ok);
        assert!(diags.is_empty(), "{diags:#?}");

        let bad_break = r#"
pub unique struct ResHandle { pub fd: u64 }
pub fn close(take h: ResHandle) {}
pub fn loop_with_break(done: bool) {
    let h = ResHandle(fd: 1)
    while true {
        if done {
            break
        }
    }
    close(h)
    close(h)
}
"#;
        let bad_diags = run_ownership(bad_break);
        assert_eq!(
            bad_diags
                .iter()
                .filter(|d| d.code == "E_USE_AFTER_MOVE")
                .count(),
            1,
            "{bad_diags:#?}"
        );
    }

    #[test]
    fn handles_parens_shadowing_match_closures_tail_moves_tuples_and_assign_indices() {
        let ok_shadow = r#"
pub fn take_vec(take v: Vec<u64>) -> usize { return v.len() }
pub fn ok_shadowing(cond: bool, opt: Option<Vec<u64>>) -> usize uses [Alloc] {
    let v: Vec<u64> = Vec.new()
    if cond {
        let mut v: u64 = 1
        ((v)) = 2
        let _ = v
    }
    while cond {
        let v: Vec<u64> = Vec.new()
        let _n = take_vec(v)
    }
    let f: fn(String) -> String uses [Alloc] = |s| s
    let s: String = String.new()
    let _ = f(s)
    let m = match opt {
        Some(v) => v.len(),
        None => 0,
    }
    return m + take_vec(v)
}
"#;
        let ok_diags = run_ownership(ok_shadow);
        assert!(ok_diags.is_empty(), "{ok_diags:#?}");

        let bad = r#"
pub fn take_vec(take v: Vec<u64>) -> usize { return v.len() }
pub fn take_pair(p: (Vec<u64>, Vec<u64>)) -> usize { return 0 }
pub fn bad_tail_borrow(v: Vec<u64>) -> Vec<u64> { v }
pub fn bad_tail_shared(s: String) -> String { s }
pub fn bad_parens_and_tuple() -> usize uses [Alloc] {
    let a: Vec<u64> = Vec.new()
    let b: Vec<u64> = Vec.new()
    let _ = (take_vec)(a)
    let _ = a.len()
    let c: Vec<u64> = Vec.new()
    let _ = take_pair((b, c))
    return b.len()
}
pub fn bad_assign_index() -> usize uses [Alloc] {
    let mut xs: Vec<u64> = Vec.new()
    xs.push(1)
    let moved: Vec<u64> = Vec.new()
    let _ = take_vec(moved)
    xs[moved.len()] = 2
    return xs.len()
}
pub fn bad_closure_borrow_return() -> usize uses [Alloc] {
    let f: fn(Vec<u64>) -> Vec<u64> = |v| v
    let v: Vec<u64> = Vec.new()
    let _ = f(v)
    return 0
}
"#;
        let diags = run_ownership(bad);
        let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(
            codes.iter().filter(|&&c| c == "E_MOVE_FROM_BORROW").count(),
            2,
            "{diags:#?}"
        );
        assert_eq!(
            codes
                .iter()
                .filter(|&&c| c == "E_SHARED_COPY_NO_ALLOC")
                .count(),
            1,
            "{diags:#?}"
        );
        assert_eq!(
            codes.iter().filter(|&&c| c == "E_USE_AFTER_MOVE").count(),
            3,
            "{diags:#?}"
        );

        let mut_patch_src = "pub fn t() {\n    let x: u64 = 1\n    x = 2\n}\n";
        let mut_diags = run_ownership(mut_patch_src);
        let mut_diag = mut_diags
            .iter()
            .find(|d| d.code == "E_MUT_REQUIRED")
            .expect("expected E_MUT_REQUIRED");
        let edit = &mut_diag.verified_patches[0].edits[0];
        let mut patched = mut_patch_src.to_string();
        patched.replace_range(edit.start..edit.end, &edit.replacement);
        assert!(patched.contains("let mut x: u64 = 1"), "{patched}");
    }
}

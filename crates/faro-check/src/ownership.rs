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
        self.check_block(module_id, &decl.body, &mut env, has_alloc, None);
    }

    fn check_block(
        &mut self,
        module_id: &str,
        block: &Block,
        env: &mut HashMap<String, BindingState>,
        has_alloc: bool,
        loop_outer: Option<&BTreeSet<String>>,
    ) {
        let outer_keys: BTreeSet<String> = env.keys().cloned().collect();
        for stmt in &block.stmts {
            self.check_stmt(module_id, stmt, env, has_alloc, loop_outer);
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
        loop_outer: Option<&BTreeSet<String>>,
    ) {
        match &stmt.kind {
            StmtKind::Let {
                is_mut,
                pattern,
                value,
                ..
            } => {
                self.check_value_move_or_copy(module_id, value, env, has_alloc, loop_outer);
                let val_ty = self.expr_ty(&value.span).cloned().unwrap_or(Ty::Error);
                self.bind_pattern(pattern, &val_ty, *is_mut, Some(stmt.span.clone()), env);
            }
            StmtKind::Return(Some(e)) => {
                self.check_value_move_or_copy(module_id, e, env, has_alloc, loop_outer);
            }
            StmtKind::Fail(e) => {
                self.check_value_move_or_copy(module_id, e, env, has_alloc, loop_outer);
            }
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            StmtKind::While { cond, body, .. } => {
                self.check_expr_borrow(module_id, cond, env, has_alloc, loop_outer);
                let mut new_outer: BTreeSet<String> = env.keys().cloned().collect();
                if let Some(enclosing) = loop_outer {
                    new_outer.extend(enclosing.iter().cloned());
                }
                self.check_block(module_id, body, env, has_alloc, Some(&new_outer));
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
                    self.check_expr_borrow(module_id, iter, env, has_alloc, loop_outer);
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
                let mut new_outer: BTreeSet<String> = env.keys().cloned().collect();
                if let Some(enclosing) = loop_outer {
                    new_outer.extend(enclosing.iter().cloned());
                }
                let mut inner_env = env.clone();
                self.bind_pattern(pattern, &elem_ty, *is_inout, None, &mut inner_env);
                self.check_block(module_id, body, &mut inner_env, has_alloc, Some(&new_outer));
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
                        self.check_expr_borrow(module_id, &b.value, env, has_alloc, loop_outer);
                    }
                    if b.cap_name == "Alloc" {
                        inner_alloc = true;
                    }
                }
                self.check_block(module_id, body, env, inner_alloc, loop_outer);
            }
            StmtKind::Assign { target, value } => {
                self.check_value_move_or_copy(module_id, value, env, has_alloc, loop_outer);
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
                self.check_expr_borrow(module_id, e, env, has_alloc, loop_outer);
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
        env: &mut HashMap<String, BindingState>,
        has_alloc: bool,
        loop_outer: Option<&BTreeSet<String>>,
    ) {
        if let Some(st) = env.get_mut(name) {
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
                        if loop_outer.is_some_and(|o| o.contains(name)) {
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
                    if loop_outer.is_some_and(|o| o.contains(name)) {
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

    fn check_binding_borrow(
        &mut self,
        name: &str,
        span: &Span,
        env: &HashMap<String, BindingState>,
    ) {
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
        env: &mut HashMap<String, BindingState>,
        has_alloc: bool,
        loop_outer: Option<&BTreeSet<String>>,
    ) {
        match &expr.kind {
            ExprKind::Ident(name) => {
                self.check_binding_move_or_copy(name, &expr.span, env, has_alloc, loop_outer);
            }
            ExprKind::SelfRef => {
                self.check_binding_move_or_copy("self", &expr.span, env, has_alloc, loop_outer);
            }
            ExprKind::Index { base, index } => {
                self.check_expr_borrow(module_id, base, env, has_alloc, loop_outer);
                self.check_expr_borrow(module_id, index, env, has_alloc, loop_outer);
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
            ExprKind::Tuple(elems) | ExprKind::Array(elems) => {
                for e in elems {
                    self.check_value_move_or_copy(module_id, e, env, has_alloc, loop_outer);
                }
            }
            _ => self.check_expr_borrow(module_id, expr, env, has_alloc, loop_outer),
        }
    }

    fn resolve_callee(&self, module_id: &str, callee: &Expr) -> Option<&'a FnInfo> {
        match &callee.kind {
            ExprKind::Ident(name) => {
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
        loop_outer: Option<&BTreeSet<String>>,
    ) {
        match &expr.kind {
            ExprKind::Ident(name) => {
                self.check_binding_borrow(name, &expr.span, env);
            }
            ExprKind::SelfRef => {
                self.check_binding_borrow("self", &expr.span, env);
            }
            ExprKind::Call { callee, args } => {
                // Struct and enum variant constructors move/copy each argument
                let is_value_ctor = match &callee.kind {
                    ExprKind::Ident(name) => {
                        self.typed.symbols.structs.contains_key(name)
                            || matches!(name.as_str(), "Some" | "Ok" | "Err")
                    }
                    ExprKind::Field { base, field } => {
                        matches!(&base.kind, ExprKind::Ident(e) if self.typed.symbols.enums.get(e).is_some_and(|info| info.variants.contains_key(field)))
                    }
                    _ => false,
                };
                if is_value_ctor {
                    for a in args {
                        self.check_value_move_or_copy(
                            module_id, &a.value, env, has_alloc, loop_outer,
                        );
                    }
                    return;
                }

                let finfo = self.resolve_callee(module_id, callee);
                if let ExprKind::Field { base, .. } = &callee.kind {
                    let recv_mode = finfo
                        .and_then(|f| f.params.first())
                        .filter(|p| p.is_self)
                        .map(|p| p.mode);
                    match recv_mode {
                        Some(ParamMode::Inout) => self.check_place_mutable(base, env),
                        Some(ParamMode::Take) => self
                            .check_value_move_or_copy(module_id, base, env, has_alloc, loop_outer),
                        _ => self.check_expr_borrow(module_id, base, env, has_alloc, loop_outer),
                    }
                }

                let non_self: Vec<(Option<&str>, ParamMode)> = finfo
                    .map(|f| {
                        f.params
                            .iter()
                            .filter(|p| !p.is_self)
                            .map(|p| (p.name.as_deref(), p.mode))
                            .collect()
                    })
                    .unwrap_or_default();

                for (i, arg) in args.iter().enumerate() {
                    let resolved_mode = if let Some(ref name) = arg.name {
                        non_self
                            .iter()
                            .find(|(pname, _)| *pname == Some(name.as_str()))
                            .map(|(_, m)| *m)
                            .or_else(|| non_self.get(i).map(|(_, m)| *m))
                    } else {
                        non_self.get(i).map(|(_, m)| *m)
                    };
                    let mode = resolved_mode.unwrap_or(if arg.is_inout {
                        ParamMode::Inout
                    } else {
                        ParamMode::Borrow
                    });
                    match mode {
                        ParamMode::Take => self.check_value_move_or_copy(
                            module_id, &arg.value, env, has_alloc, loop_outer,
                        ),
                        ParamMode::Inout => self.check_place_mutable(&arg.value, env),
                        ParamMode::Borrow => self
                            .check_expr_borrow(module_id, &arg.value, env, has_alloc, loop_outer),
                    }
                }
            }
            ExprKind::Unary { expr: e, .. }
            | ExprKind::Field { base: e, .. }
            | ExprKind::Await(e)
            | ExprKind::Try(e) => {
                self.check_expr_borrow(module_id, e, env, has_alloc, loop_outer);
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
                self.check_expr_borrow(module_id, lhs, env, has_alloc, loop_outer);
                self.check_expr_borrow(module_id, rhs, env, has_alloc, loop_outer);
            }
            ExprKind::Tuple(es) => {
                for e in es {
                    self.check_expr_borrow(module_id, e, env, has_alloc, loop_outer);
                }
            }
            ExprKind::Array(es) => {
                for e in es {
                    self.check_value_move_or_copy(module_id, e, env, has_alloc, loop_outer);
                }
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                self.check_expr_borrow(module_id, cond, env, has_alloc, loop_outer);
                let mut then_env = env.clone();
                self.check_block(module_id, then_block, &mut then_env, has_alloc, loop_outer);
                let mut else_env = env.clone();
                if let Some(eb) = else_branch {
                    self.check_expr_borrow(module_id, eb, &mut else_env, has_alloc, loop_outer);
                }
                for (k, st) in env.iter_mut() {
                    let t_moved = then_env.get(k).and_then(|s| s.moved_at.clone());
                    let e_moved = else_env.get(k).and_then(|s| s.moved_at.clone());
                    st.moved_at = t_moved.or(e_moved);
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.check_expr_borrow(module_id, scrutinee, env, has_alloc, loop_outer);
                let mut merged = env.clone();
                for arm in arms {
                    let mut arm_env = env.clone();
                    match &arm.body {
                        ArmBody::Expr(e) | ArmBody::Fail(e) => {
                            self.check_expr_borrow(
                                module_id,
                                e,
                                &mut arm_env,
                                has_alloc,
                                loop_outer,
                            );
                        }
                        ArmBody::Return(Some(e)) => {
                            self.check_value_move_or_copy(
                                module_id,
                                e,
                                &mut arm_env,
                                has_alloc,
                                loop_outer,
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
                self.check_block(module_id, b, env, has_alloc, loop_outer);
            }
            ExprKind::Closure { body, .. } => {
                self.check_expr_borrow(module_id, body, env, has_alloc, loop_outer);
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
}

use crate::symbols::{
    check_reserved_shadow, eval_const_usize, type_head_name, FnInfo, SymbolTable,
};
use crate::ty::{PrimTy, RetTy, Ty, TypeProperties};
use crate::value_form::{check_type_well_formed, classify_ty, validate_type_definitions};
use crate::{CheckUnit, TypeCheckOutput};
use faro_diag::{Diagnostic, JsonValue, Span};
use faro_syntax::ast::*;
use std::collections::{BTreeSet, HashMap};

pub fn check_files(units: &[CheckUnit<'_>]) -> TypeCheckOutput {
    let mut symbols = SymbolTable::with_prelude();
    let mut diagnostics = Vec::new();

    for unit in units {
        symbols.collect_file_pass1(unit.module_id, unit.file, &mut diagnostics);
    }
    for unit in units {
        symbols.collect_file_pass2(unit.module_id, unit.file, &mut diagnostics);
    }
    let type_props = validate_type_definitions(&symbols, &mut diagnostics);

    let mut checker = TypeChecker {
        symbols,
        type_props,
        expr_types: HashMap::new(),
        expr_errors: HashMap::new(),
        diagnostics,
        scopes: Vec::new(),
        local_errors: Vec::new(),
        current_module: String::new(),
        inline_mod_stack: Vec::new(),
        current_ret: RetTy::unit(),
        current_type_params: Vec::new(),
        contract_mode: ContractMode::None,
        infer_closure_ret: None,
    };

    for unit in units {
        checker.current_module = unit.module_id.to_string();
        checker.check_file(unit.file);
    }

    TypeCheckOutput {
        symbols: checker.symbols,
        type_props: checker.type_props,
        expr_types: checker.expr_types,
        expr_errors: checker.expr_errors,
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

struct MatchScrutinee<'a> {
    ty: &'a Ty,
    errs: &'a BTreeSet<String>,
    enum_name: Option<&'a str>,
    union_errs: Option<&'a BTreeSet<String>>,
}

struct TypeChecker {
    symbols: SymbolTable,
    type_props: HashMap<String, TypeProperties>,
    expr_types: HashMap<(String, usize, usize), Ty>,
    expr_errors: HashMap<(String, usize, usize), BTreeSet<String>>,
    diagnostics: Vec<Diagnostic>,
    scopes: Vec<HashMap<String, Ty>>,
    local_errors: Vec<HashMap<String, BTreeSet<String>>>,
    current_module: String,
    inline_mod_stack: Vec<String>,
    current_ret: RetTy,
    current_type_params: Vec<String>,
    contract_mode: ContractMode,
    infer_closure_ret: Option<Option<Ty>>,
}

impl TypeChecker {
    fn span_key(span: &Span) -> (String, usize, usize) {
        (span.file.clone(), span.start, span.end)
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
        self.local_errors.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
        self.local_errors.pop();
    }

    fn define_local(&mut self, name: String, ty: Ty) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name, ty);
        }
    }

    fn define_local_errors(&mut self, name: String, errs: BTreeSet<String>) {
        if errs.is_empty() {
            return;
        }
        if let Some(scope) = self.local_errors.last_mut() {
            scope.insert(name, errs);
        }
    }

    fn assign_local_errors(&mut self, name: &str, errs: Option<BTreeSet<String>>) {
        for (scope, err_scope) in self
            .scopes
            .iter()
            .rev()
            .zip(self.local_errors.iter_mut().rev())
        {
            if scope.contains_key(name) {
                match errs {
                    Some(es) if !es.is_empty() => {
                        err_scope.insert(name.to_string(), es);
                    }
                    _ => {
                        err_scope.remove(name);
                    }
                }
                return;
            }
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

    fn lookup_local_errors(&self, name: &str) -> Option<BTreeSet<String>> {
        for (scope, err_scope) in self.scopes.iter().rev().zip(self.local_errors.iter().rev()) {
            if scope.contains_key(name) {
                return err_scope.get(name).cloned();
            }
        }
        None
    }

    fn record_expr_ty(&mut self, span: &Span, ty: Ty) -> Ty {
        self.expr_types.insert(Self::span_key(span), ty.clone());
        ty
    }

    fn record_expr_errors(&mut self, span: &Span, errs: BTreeSet<String>) {
        if !errs.is_empty() {
            self.expr_errors.insert(Self::span_key(span), errs);
        }
    }

    fn expr_errors_of(&self, expr: &Expr) -> Option<BTreeSet<String>> {
        self.expr_errors.get(&Self::span_key(&expr.span)).cloned()
    }

    fn require_handled_error(&mut self, expr: &Expr, span: &Span) {
        if let Some(errs) = self.expr_errors_of(expr) {
            if !errs.is_empty() {
                let joined: Vec<String> = errs.iter().cloned().collect();
                self.diagnostics.push(
                    Diagnostic::error(
                        "E_UNHANDLED_ERROR",
                        span.clone(),
                        format!(
                            "Unhandled fallible expression with error(s) `{}`: handle with `?` or `match`.",
                            joined.join(" | ")
                        ),
                    )
                    .with_context(
                        "errors",
                        JsonValue::List(joined.into_iter().map(JsonValue::Str).collect()),
                    ),
                );
            }
        }
    }

    fn result_ctor_arg<'a>(&self, expr: &'a Expr) -> Option<(bool, &'a Expr)> {
        let mut cur = expr;
        while let ExprKind::Tuple(elems) = &cur.kind {
            if elems.len() == 1 {
                cur = &elems[0];
            } else {
                break;
            }
        }
        if let ExprKind::Call { callee, args } = &cur.kind {
            if let ExprKind::Ident(name) = &callee.kind {
                if self.lookup_local(name).is_none() && args.len() == 1 {
                    if name == "Ok" {
                        return Some((true, &args[0].value));
                    }
                    if name == "Err" {
                        return Some((false, &args[0].value));
                    }
                }
            }
        }
        None
    }

    fn check_let_none_shadow(&mut self, pat: &Pattern) {
        match &pat.kind {
            PatternKind::Ident(name) if name == "None" => {
                check_reserved_shadow(
                    name,
                    &pat.span,
                    self.contract_mode.is_contract(),
                    &mut self.diagnostics,
                );
            }
            PatternKind::Tuple(elems) => {
                for e in elems {
                    self.check_let_none_shadow(e);
                }
            }
            _ => {}
        }
    }

    fn block_tail_errors(&self, block: &Block) -> Option<BTreeSet<String>> {
        match block.stmts.last() {
            Some(Stmt {
                kind: StmtKind::Expr(e),
                ..
            }) => self.expr_errors_of(e),
            _ => None,
        }
    }

    fn check_file(&mut self, file: &File) {
        for item in &file.items {
            self.check_item(item);
        }
    }

    fn check_item(&mut self, item: &Item) {
        match &item.kind {
            ItemKind::Fn(f) => {
                let finfo = if let Some(mod_name) = self.inline_mod_stack.last() {
                    self.symbols
                        .mod_fns
                        .get(&(mod_name.clone(), f.sig.name.clone()))
                        .cloned()
                } else {
                    self.symbols
                        .lookup_fn(&self.current_module, &f.sig.name)
                        .cloned()
                };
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
                            self.require_handled_error(expr, &expr.span);
                            if !ty.is_error() && ty != Ty::Prim(PrimTy::Bool) {
                                self.diagnostics.push(Diagnostic::error(
                                    "E_CONTRACT_NOT_BOOL",
                                    sp.clone(),
                                    format!(
                                        "Struct `invariant` must have type `bool`, found `{}`.",
                                        ty.display()
                                    ),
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
                let self_ty = self
                    .symbols
                    .resolve_type_expr(self_ty_ast, &impl_tps, &mut tmp);
                let recv_name = type_head_name(&self_ty);
                let trait_name = imp.for_type.as_ref().map(|_| match &imp.target_or_trait {
                    TypeExpr::Named { path, .. } => path.segments.join("."),
                    _ => String::new(),
                });
                for m in &imp.methods {
                    let minfo = recv_name
                        .as_deref()
                        .and_then(|r| {
                            self.symbols.lookup_impl_method(
                                trait_name.as_deref(),
                                r,
                                &m.func.sig.name,
                            )
                        })
                        .cloned();
                    if let Some(info) = minfo {
                        self.check_fn_decl(&m.func, &info);
                    }
                }
            }
            ItemKind::Const(c) => {
                let expected = self.symbols.consts.get(&c.name).map(|ci| ci.ty.clone());
                let ty = self.check_expr(&c.value, expected.as_ref());
                self.require_handled_error(&c.value, &c.value.span);
                if let Some(exp) = expected {
                    self.expect_assignable(&ty, &exp, &c.value.span);
                }
            }
            ItemKind::Static(s) => {
                let expected = self.symbols.statics.get(&s.name).map(|si| si.ty.clone());
                let ty = self.check_expr(&s.value, expected.as_ref());
                self.require_handled_error(&s.value, &s.value.span);
                if let Some(exp) = expected {
                    self.expect_assignable(&ty, &exp, &s.value.span);
                }
            }
            ItemKind::Comptime(block) => {
                self.push_scope();
                self.check_block(block, None, false);
                self.pop_scope();
            }
            ItemKind::Mod(m) => {
                if let Some(items) = &m.items {
                    let prev_mod = self.current_module.clone();
                    self.current_module = format!("{prev_mod}::{}", m.name);
                    self.inline_mod_stack.push(m.name.clone());
                    for sub in items {
                        self.check_item(sub);
                    }
                    self.inline_mod_stack.pop();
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
        let prev_infer = self.infer_closure_ret.take();
        self.current_ret = info.ret.clone();
        self.current_type_params = info.type_params.clone();
        self.infer_closure_ret = None;

        self.push_scope();
        for p in &info.params {
            if let Some(ref name) = p.name {
                self.define_local(name.clone(), p.ty.clone());
            }
        }

        if let Some(contract) = &f.contract {
            self.check_contract(contract, info);
        }

        let body_ty = self.check_block(&f.body, Some(&info.ret.ty), false);
        if !info.ret.ty.is_error() && info.ret.ty != Ty::Prim(PrimTy::Unit) && !body_ty.is_never() {
            self.expect_assignable(&body_ty, &info.ret.ty, &f.body.span);
        }

        self.pop_scope();
        self.current_ret = prev_ret;
        self.current_type_params = prev_tps;
        self.infer_closure_ret = prev_infer;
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
                        Ty::ErrorUnion(info.ret.errors.clone())
                    };
                    self.define_local("err".into(), err_ty);
                    (e, sp, ContractMode::Onfail)
                }
            };
            self.contract_mode = mode;
            let ty = self.check_expr(expr, Some(&Ty::Prim(PrimTy::Bool)));
            self.require_handled_error(expr, &expr.span);
            if !ty.is_error() && ty != Ty::Prim(PrimTy::Bool) {
                self.diagnostics.push(Diagnostic::error(
                    "E_CONTRACT_NOT_BOOL",
                    sp.clone(),
                    format!(
                        "Contract clause must have type `bool`, found `{}`.",
                        ty.display()
                    ),
                ));
            }
            self.contract_mode = prev_mode;
            self.pop_scope();
        }
    }

    fn check_block(
        &mut self,
        block: &Block,
        expected_tail: Option<&Ty>,
        is_value_expr: bool,
    ) -> Ty {
        self.push_scope();
        let mut last_ty = Ty::Prim(PrimTy::Unit);
        let len = block.stmts.len();
        for (idx, stmt) in block.stmts.iter().enumerate() {
            let is_last = idx + 1 == len;
            let stmt_expected = if is_last { expected_tail } else { None };
            let tail_value = is_last && is_value_expr;
            last_ty = self.check_stmt(stmt, stmt_expected, tail_value);
        }
        self.pop_scope();
        last_ty
    }

    fn check_stmt(&mut self, stmt: &Stmt, expected: Option<&Ty>, is_tail_value_expr: bool) -> Ty {
        match &stmt.kind {
            StmtKind::Let {
                pattern, ty, value, ..
            } => {
                let mut resolve_diags = Vec::new();
                let annot = ty.as_ref().map(|t| {
                    self.symbols
                        .resolve_type_expr(t, &self.current_type_params, &mut resolve_diags)
                });
                self.diagnostics.extend(resolve_diags);
                if let (Some(ref texpr), Some(ref exp)) = (ty, &annot) {
                    check_type_well_formed(exp, texpr.span(), &self.symbols, &mut self.diagnostics);
                }
                self.check_let_none_shadow(pattern);
                let val_ty = self.check_expr(value, annot.as_ref());
                let bound_ty = if let Some(exp) = annot {
                    self.require_handled_error(value, &value.span);
                    self.expect_assignable(&val_ty, &exp, &value.span);
                    exp
                } else {
                    let is_bindable_ident = matches!(
                        &pattern.kind,
                        PatternKind::Ident(n) if n != "_" && n != "None"
                    );
                    if !is_bindable_ident {
                        self.require_handled_error(value, &value.span);
                    }
                    self.default_literal_ty(&val_ty)
                };
                self.bind_pattern(pattern, &bound_ty);
                if let PatternKind::Ident(name) = &pattern.kind {
                    if name != "_" && name != "None" {
                        if let Some(errs) = self.expr_errors_of(value) {
                            self.define_local_errors(name.clone(), errs);
                        }
                    }
                }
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
                self.check_return_value(opt_expr.as_ref(), &stmt.span);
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
                self.require_handled_error(expr, &expr.span);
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
                self.require_handled_error(cond, &cond.span);
                self.expect_assignable(&cty, &Ty::Prim(PrimTy::Bool), &cond.span);
                for clause in clauses {
                    let prev = self.contract_mode;
                    match clause {
                        LoopClause::Invariant(e, sp) => {
                            self.contract_mode = ContractMode::Invariant;
                            let ty = self.check_expr(e, Some(&Ty::Prim(PrimTy::Bool)));
                            self.require_handled_error(e, &e.span);
                            if !ty.is_error() && ty != Ty::Prim(PrimTy::Bool) {
                                self.diagnostics.push(Diagnostic::error(
                                    "E_CONTRACT_NOT_BOOL",
                                    sp.clone(),
                                    format!(
                                        "Loop `invariant` must have type `bool`, found `{}`.",
                                        ty.display()
                                    ),
                                ));
                            }
                        }
                        LoopClause::Decreases(e, sp) => {
                            self.contract_mode = ContractMode::Decreases;
                            let ty = self.check_expr(e, None);
                            self.require_handled_error(e, &e.span);
                            if !ty.is_error() && !ty.is_int_like() {
                                self.diagnostics.push(Diagnostic::error(
                                    "E_DECREASES_NOT_INT",
                                    sp.clone(),
                                    format!(
                                        "Loop `decreases` metric must be an integer type, found `{}`.",
                                        ty.display()
                                    ),
                                ));
                            }
                        }
                    }
                    self.contract_mode = prev;
                }
                self.check_block(body, None, false);
                if matches!(cond.kind, ExprKind::Bool(true)) && !block_contains_break(body) {
                    Ty::Prim(PrimTy::Never)
                } else {
                    Ty::Prim(PrimTy::Unit)
                }
            }
            StmtKind::For {
                pattern,
                iter,
                body,
                ..
            } => {
                let iter_ty = self.check_expr(iter, None);
                self.require_handled_error(iter, &iter.span);
                let elem_ty = self.iterable_elem_ty(&iter_ty, &iter.span);
                self.push_scope();
                self.bind_pattern(pattern, &elem_ty);
                self.check_block(body, None, false);
                self.pop_scope();
                Ty::Prim(PrimTy::Unit)
            }
            StmtKind::With { bindings, body } => {
                for b in bindings {
                    self.check_expr(&b.value, None);
                    self.require_handled_error(&b.value, &b.value.span);
                }
                self.check_block(body, expected, is_tail_value_expr)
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
                self.check_place_write_permission(target, &target.span, false);
                let rhs_ty = self.check_expr(value, Some(&lhs_ty));
                self.require_handled_error(value, &value.span);
                self.expect_assignable(&rhs_ty, &lhs_ty, &value.span);
                if let ExprKind::Ident(name) = &target.kind {
                    self.assign_local_errors(name, None);
                }
                Ty::Prim(PrimTy::Unit)
            }
            StmtKind::Expr(e) => {
                let ty = self.check_expr(e, expected);
                if !is_tail_value_expr {
                    self.require_handled_error(e, &e.span);
                }
                ty
            }
        }
    }

    fn check_return_value(&mut self, opt_expr: Option<&Expr>, span: &Span) {
        if let Some(mut acc) = self.infer_closure_ret.take() {
            let got = match opt_expr {
                Some(e) => {
                    let t = self.check_expr(e, acc.as_ref());
                    self.require_handled_error(e, &e.span);
                    t
                }
                None => Ty::Prim(PrimTy::Unit),
            };
            let err_span = opt_expr.map_or(span, |e| &e.span);
            acc = Some(match acc {
                Some(prev) => self.expect_common_type(&prev, &got, err_span),
                None => got,
            });
            self.infer_closure_ret = Some(acc);
            return;
        }
        let expected_ret = self.current_ret.ty.clone();
        match opt_expr {
            Some(e) => {
                let got = self.check_expr(e, Some(&expected_ret));
                self.require_handled_error(e, &e.span);
                self.expect_assignable(&got, &expected_ret, &e.span);
            }
            None => {
                self.expect_assignable(&Ty::Prim(PrimTy::Unit), &expected_ret, span);
            }
        }
    }

    fn is_immutable_ref_ty(ty: &Ty) -> bool {
        matches!(ty, Ty::Named { name, .. } if name == "Ref")
    }

    fn check_place_write_permission(
        &mut self,
        place: &Expr,
        span: &Span,
        mut emitted_ref_err: bool,
    ) {
        let mut cur = place;
        loop {
            match &cur.kind {
                ExprKind::Tuple(elems) if elems.len() == 1 => {
                    cur = &elems[0];
                }
                ExprKind::Field { base, field } => {
                    if let Some(base_ty) = self.expr_types.get(&Self::span_key(&base.span)).cloned()
                    {
                        if !emitted_ref_err && Self::is_immutable_ref_ty(&base_ty) {
                            self.diagnostics.push(Diagnostic::error(
                                "E_IMMUTABLE_REF_WRITE",
                                span.clone(),
                                format!(
                                    "Cannot mutate field `{field}` through immutable `{}` (use `MutRef`).",
                                    base_ty.display()
                                ),
                            ));
                            emitted_ref_err = true;
                        }
                        let unwrapped = self.unwrap_ref_ty(&base_ty);
                        if let Ty::Named { name, .. } = unwrapped {
                            if let Some(sinfo) = self.symbols.structs.get(&name) {
                                if sinfo.module_id != self.current_module
                                    && sinfo.module_id != "<prelude>"
                                {
                                    self.diagnostics.push(Diagnostic::error(
                                        "E_PUB_FIELD_READONLY",
                                        span.clone(),
                                        format!(
                                            "Field `{name}.{field}` is read-only outside module `{}`; mutate via a method on `{name}`.",
                                            sinfo.module_id
                                        ),
                                    ));
                                }
                            }
                        }
                    }
                    cur = base;
                }
                ExprKind::Index { base, .. } => {
                    if let Some(base_ty) = self.expr_types.get(&Self::span_key(&base.span)).cloned()
                    {
                        if !emitted_ref_err && Self::is_immutable_ref_ty(&base_ty) {
                            self.diagnostics.push(Diagnostic::error(
                                "E_IMMUTABLE_REF_WRITE",
                                span.clone(),
                                format!(
                                    "Cannot mutate element through immutable `{}` (use `MutRef`).",
                                    base_ty.display()
                                ),
                            ));
                            emitted_ref_err = true;
                        }
                    }
                    cur = base;
                }
                _ => break,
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
                } else if path.len() == 1 && (path[0] == "Ok" || path[0] == "Err") {
                    if let Some(p) = args.first() {
                        self.bind_pattern(p, ty);
                    }
                } else if path.len() == 2 {
                    let ename = &path[0];
                    let vname = &path[1];
                    if let Some(einfo) = self.symbols.enums.get(ename).cloned() {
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
                                self.bind_pattern(p, &inst_pt);
                            }
                        }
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
                if let Some(errs) = self.lookup_local_errors(name) {
                    self.record_expr_errors(&expr.span, errs);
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
                if let Some(mod_name) = self.inline_mod_stack.last() {
                    if let Some(f) = self.symbols.mod_fns.get(&(mod_name.clone(), name.clone())) {
                        return Ty::Fn {
                            params: f.params.iter().map(|p| (p.mode, p.ty.clone())).collect(),
                            ret: Box::new(f.ret.clone()),
                            uses: f.uses.clone(),
                        };
                    }
                }
                if let Some(f) = self.symbols.lookup_fn(&self.current_module, name) {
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
                1 => {
                    let ty = self.check_expr(&elems[0], expected);
                    if let Some(errs) = self.expr_errors_of(&elems[0]) {
                        self.record_expr_errors(&expr.span, errs);
                    }
                    ty
                }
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
                            let t = self.check_expr(e, exp);
                            self.require_handled_error(e, &e.span);
                            t
                        })
                        .collect();
                    Ty::Tuple(tys)
                }
            },
            ExprKind::Array(elems) => {
                let exp_elem = match expected {
                    Some(Ty::Array(et, _)) => Some((**et).clone()),
                    Some(Ty::Named { name, args })
                        if matches!(
                            name.as_str(),
                            "Slice" | "MutSlice" | "Vec" | "StaticSlice"
                        ) =>
                    {
                        args.first().cloned()
                    }
                    _ => None,
                };
                let concrete_exp = exp_elem.as_ref().filter(|t| !is_placeholder_ty(t)).cloned();
                let mut elem_ty: Option<Ty> = concrete_exp.clone();
                for e in elems {
                    let hint = elem_ty.as_ref().or(exp_elem.as_ref());
                    let t = self.check_expr(e, hint);
                    self.require_handled_error(e, &e.span);
                    if let Some(ref fixed) = concrete_exp {
                        self.expect_assignable(&t, fixed, &e.span);
                    } else {
                        elem_ty = Some(match elem_ty {
                            Some(prev) => self.expect_common_type(&prev, &t, &e.span),
                            None => t,
                        });
                    }
                }
                let final_elem = elem_ty.unwrap_or(Ty::Error);
                match expected {
                    Some(Ty::Named { name, .. })
                        if matches!(
                            name.as_str(),
                            "Slice" | "MutSlice" | "Vec" | "StaticSlice"
                        ) =>
                    {
                        Ty::Named {
                            name: name.clone(),
                            args: vec![final_elem],
                        }
                    }
                    _ => Ty::Array(Box::new(final_elem), elems.len()),
                }
            }
            ExprKind::ArrayRepeat { elem, count } => {
                let exp_elem = match expected {
                    Some(Ty::Array(et, _)) => Some((**et).clone()),
                    Some(Ty::Named { name, args })
                        if matches!(
                            name.as_str(),
                            "Slice" | "MutSlice" | "Vec" | "StaticSlice"
                        ) =>
                    {
                        args.first().cloned()
                    }
                    _ => None,
                };
                let et = self.check_expr(elem, exp_elem.as_ref());
                self.require_handled_error(elem, &elem.span);
                let ct = self.check_expr(count, Some(&Ty::Prim(PrimTy::Usize)));
                self.require_handled_error(count, &count.span);
                self.expect_assignable(&ct, &Ty::Prim(PrimTy::Usize), &count.span);
                let n = eval_const_usize(count).unwrap_or(0);
                match expected {
                    Some(Ty::Named { name, .. })
                        if matches!(
                            name.as_str(),
                            "Slice" | "MutSlice" | "Vec" | "StaticSlice"
                        ) =>
                    {
                        Ty::Named {
                            name: name.clone(),
                            args: vec![et],
                        }
                    }
                    _ => Ty::Array(Box::new(et), n),
                }
            }
            ExprKind::Unary { op, expr: inner } => match op {
                UnaryOp::Neg => {
                    let t = self.check_expr(inner, expected);
                    self.require_handled_error(inner, &inner.span);
                    if !t.is_error() && !t.is_numeric_like() {
                        self.diagnostics.push(Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            expr.span.clone(),
                            format!(
                                "Unary `-` requires a numeric type, found `{}`.",
                                t.display()
                            ),
                        ));
                        return Ty::Error;
                    }
                    t
                }
                UnaryOp::Not => {
                    let t = self.check_expr(inner, Some(&Ty::Prim(PrimTy::Bool)));
                    self.require_handled_error(inner, &inner.span);
                    self.expect_assignable(&t, &Ty::Prim(PrimTy::Bool), &inner.span);
                    Ty::Prim(PrimTy::Bool)
                }
            },
            ExprKind::Binary { op, lhs, rhs } => {
                self.check_binary(*op, lhs, rhs, expected, &expr.span)
            }
            ExprKind::Field { base, field } => self.check_field(base, field, expected, &expr.span),
            ExprKind::Await(inner) => {
                let ty = self.check_expr(inner, expected);
                if let Some(errs) = self.expr_errors_of(inner) {
                    self.record_expr_errors(&expr.span, errs);
                }
                ty
            }
            ExprKind::Try(inner) => self.check_try(inner, expected, &expr.span),
            ExprKind::Index { base, index } => {
                let bty = self.check_expr(base, None);
                self.require_handled_error(base, &base.span);
                let ity = self.check_expr(index, Some(&Ty::Prim(PrimTy::Usize)));
                self.require_handled_error(index, &index.span);
                self.expect_assignable(&ity, &Ty::Prim(PrimTy::Usize), &index.span);
                let unwrapped = self.unwrap_ref_ty(&bty);
                match unwrapped {
                    Ty::Error => Ty::Error,
                    Ty::Array(elem, _) => (*elem).clone(),
                    Ty::Named { name, args }
                        if matches!(
                            name.as_str(),
                            "Slice" | "MutSlice" | "Vec" | "StaticSlice"
                        ) =>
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
                let (exp_params, exp_ret_ty, exp_ret_errors) = match expected {
                    Some(Ty::Fn {
                        params: ps, ret, ..
                    }) => (
                        Some(ps.clone()),
                        if contains_type_param(&ret.ty) {
                            None
                        } else {
                            Some(ret.ty.clone())
                        },
                        ret.errors.clone(),
                    ),
                    _ => (None, None, BTreeSet::new()),
                };
                self.push_scope();
                let mut bound_params = Vec::new();
                for (i, cp) in params.iter().enumerate() {
                    check_reserved_shadow(
                        &cp.name,
                        &cp.span,
                        self.contract_mode.is_contract(),
                        &mut self.diagnostics,
                    );
                    let pty = exp_params
                        .as_ref()
                        .and_then(|ps| ps.get(i))
                        .map(|(_, t)| t.clone())
                        .filter(|t| !contains_type_param(t))
                        .unwrap_or(Ty::IntVar);
                    let mode = if cp.is_inout {
                        ParamMode::Inout
                    } else {
                        ParamMode::Borrow
                    };
                    self.define_local(cp.name.clone(), pty.clone());
                    bound_params.push((mode, pty));
                }
                let prev_ret = self.current_ret.clone();
                let prev_infer_ret = self.infer_closure_ret.take();
                if let Some(ref ert) = exp_ret_ty {
                    self.current_ret = RetTy {
                        ty: ert.clone(),
                        errors: exp_ret_errors.clone(),
                    };
                    self.infer_closure_ret = None;
                } else {
                    self.current_ret = RetTy {
                        ty: Ty::TypeParam("_".into()),
                        errors: exp_ret_errors.clone(),
                    };
                    self.infer_closure_ret = Some(None);
                }
                let body_ty = self.check_expr(body, exp_ret_ty.as_ref());
                self.require_handled_error(body, &body.span);
                let inferred_ret = self.infer_closure_ret.take().flatten();
                self.current_ret = prev_ret;
                self.infer_closure_ret = prev_infer_ret;
                self.pop_scope();

                let ret_ty = match (exp_ret_ty, inferred_ret) {
                    (Some(ert), _) => {
                        if body_ty.is_never() {
                            ert
                        } else {
                            body_ty
                        }
                    }
                    (None, Some(inf)) => {
                        if body_ty.is_never() || body_ty.is_error() {
                            inf
                        } else {
                            self.expect_common_type(&inf, &body_ty, &body.span)
                        }
                    }
                    (None, None) => body_ty,
                };
                Ty::Fn {
                    params: bound_params,
                    ret: Box::new(RetTy {
                        ty: ret_ty,
                        errors: exp_ret_errors,
                    }),
                    uses: vec![],
                }
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                let cty = self.check_expr(cond, Some(&Ty::Prim(PrimTy::Bool)));
                self.require_handled_error(cond, &cond.span);
                self.expect_assignable(&cty, &Ty::Prim(PrimTy::Bool), &cond.span);
                let then_ty = self.check_block(then_block, expected, else_branch.is_some());
                if let Some(eb) = else_branch {
                    let else_hint = expected.or(if then_ty.is_never() {
                        None
                    } else {
                        Some(&then_ty)
                    });
                    let else_ty = self.check_expr(eb, else_hint);
                    let mut merged_errs = self.block_tail_errors(then_block).unwrap_or_default();
                    if let Some(ee) = self.expr_errors_of(eb) {
                        merged_errs.extend(ee);
                    }
                    self.record_expr_errors(&expr.span, merged_errs);
                    self.expect_common_type(&then_ty, &else_ty, &eb.span)
                } else {
                    Ty::Prim(PrimTy::Unit)
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.check_match(scrutinee, arms, expected, &expr.span)
            }
            ExprKind::Unsafe(b) | ExprKind::Comptime(b) | ExprKind::Block(b) => {
                let ty = self.check_block(b, expected, true);
                if let Some(errs) = self.block_tail_errors(b) {
                    self.record_expr_errors(&expr.span, errs);
                }
                ty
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
                self.require_handled_error(lhs, &lhs.span);
                let rt = self.check_expr(rhs, Some(&Ty::Prim(PrimTy::Bool)));
                self.require_handled_error(rhs, &rhs.span);
                self.expect_assignable(&lt, &Ty::Prim(PrimTy::Bool), &lhs.span);
                self.expect_assignable(&rt, &Ty::Prim(PrimTy::Bool), &rhs.span);
                Ty::Prim(PrimTy::Bool)
            }
            Add | Sub | Mul | Div | Rem => {
                let lt = self.check_expr(lhs, expected);
                self.require_handled_error(lhs, &lhs.span);
                let rt = self.check_expr(rhs, Some(&lt));
                self.require_handled_error(rhs, &rhs.span);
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
                self.require_handled_error(lhs, &lhs.span);
                let rt = self.check_expr(rhs, Some(&lt));
                self.require_handled_error(rhs, &rhs.span);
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
                self.require_handled_error(lhs, &lhs.span);
                let rt = self.check_expr(rhs, Some(&lt));
                self.require_handled_error(rhs, &rhs.span);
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
                let lhs_is_err_ctor = matches!(self.result_ctor_arg(lhs), Some((false, _)));
                let lt = self.check_expr(lhs, None);
                let rt = self.check_expr(rhs, if lhs_is_err_ctor { None } else { Some(&lt) });
                let lhs_errs = self.expr_errors_of(lhs).unwrap_or_default();
                let rhs_errs = self.expr_errors_of(rhs).unwrap_or_default();
                let lhs_ctor = self.result_ctor_arg(lhs).map(|(ok, _)| ok);
                let rhs_ctor = self.result_ctor_arg(rhs).map(|(ok, _)| ok);

                if let (false, Some(is_ok), true) =
                    (lhs_errs.is_empty(), rhs_ctor, rhs_errs.is_empty())
                {
                    self.check_fallible_eq(&lt, &lhs_errs, &rt, is_ok, span);
                } else if let (false, Some(is_ok), true) =
                    (rhs_errs.is_empty(), lhs_ctor, lhs_errs.is_empty())
                {
                    self.check_fallible_eq(&rt, &rhs_errs, &lt, is_ok, span);
                } else {
                    self.require_handled_error(lhs, &lhs.span);
                    self.require_handled_error(rhs, &rhs.span);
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
                            self.expect_common_type(&lt, &rt, span);
                        }
                    }
                }
                Ty::Prim(PrimTy::Bool)
            }
            Range => {
                let lt = self.check_expr(lhs, None);
                self.require_handled_error(lhs, &lhs.span);
                let rt = self.check_expr(rhs, Some(&lt));
                self.require_handled_error(rhs, &rhs.span);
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

    fn check_fallible_eq(
        &mut self,
        ok_ty: &Ty,
        errs: &BTreeSet<String>,
        ctor_inner_ty: &Ty,
        is_ok: bool,
        span: &Span,
    ) {
        if is_ok {
            if !ok_ty.is_error() && !ctor_inner_ty.is_error() {
                let lprops = classify_ty(ok_ty, &self.symbols);
                let rprops = classify_ty(ctor_inner_ty, &self.symbols);
                if !lprops.structural_eq || !rprops.structural_eq {
                    self.diagnostics.push(Diagnostic::error(
                        "E_NO_STRUCTURAL_EQ",
                        span.clone(),
                        format!(
                            "Structural `==`/`!=` is not defined for `{}` and `{}` (forbidden on floats, `unique`, mutable views, and closures).",
                            ok_ty.display(),
                            ctor_inner_ty.display()
                        ),
                    ));
                } else {
                    self.expect_common_type(ok_ty, ctor_inner_ty, span);
                }
            }
        } else if !ctor_inner_ty.is_error() {
            let rprops = classify_ty(ctor_inner_ty, &self.symbols);
            if !rprops.structural_eq {
                self.diagnostics.push(Diagnostic::error(
                    "E_NO_STRUCTURAL_EQ",
                    span.clone(),
                    format!(
                        "Structural `==`/`!=` is not defined for error type `{}`.",
                        ctor_inner_ty.display()
                    ),
                ));
            } else {
                let matches_err = match ctor_inner_ty {
                    Ty::Named { name, .. } => errs.contains(name),
                    Ty::ErrorUnion(es) => es.is_subset(errs),
                    _ => false,
                };
                if !matches_err {
                    let expected_str = errs.iter().cloned().collect::<Vec<_>>().join(" | ");
                    self.diagnostics.push(Diagnostic::error(
                        "E_TYPE_MISMATCH",
                        span.clone(),
                        format!(
                            "Type mismatch: error `{}` is not in fallible error set `{}`.",
                            ctor_inner_ty.display(),
                            expected_str
                        ),
                    ));
                }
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

    fn check_field(&mut self, base: &Expr, field: &str, expected: Option<&Ty>, span: &Span) -> Ty {
        // Enum variant value: `EnumName.Variant`
        if let ExprKind::Ident(ename) = &base.kind {
            if self.lookup_local(ename).is_none() {
                if let Some(einfo) = self.symbols.enums.get(ename) {
                    if einfo.variants.contains_key(field) {
                        let args = if einfo.type_params.is_empty() {
                            vec![]
                        } else if let Some(Ty::Named { name, args: eargs }) = expected {
                            if name == ename && eargs.len() == einfo.type_params.len() {
                                eargs.clone()
                            } else {
                                vec![Ty::TypeParam("_".into()); einfo.type_params.len()]
                            }
                        } else {
                            vec![Ty::TypeParam("_".into()); einfo.type_params.len()]
                        };
                        return Ty::Named {
                            name: ename.clone(),
                            args,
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
        self.require_handled_error(base, &base.span);
        if base_ty.is_error() {
            return Ty::Error;
        }

        // Transparent field projection through `Ref<T>` / `MutRef<T>`
        let unwrapped = self.unwrap_ref_ty(&base_ty);

        // Mmio<T> register field access (§8.3): T must be @repr(C) and field must be Volatile<U>
        if let Ty::Named { name, args } = &unwrapped {
            if name == "Mmio" {
                if let Some(Ty::Named {
                    name: reg_name,
                    args: reg_args,
                }) = args.first()
                {
                    if let Some(sinfo) = self.symbols.structs.get(reg_name) {
                        if !sinfo.is_repr_c {
                            self.diagnostics.push(Diagnostic::error(
                                "E_MMIO_NOT_REPR_C",
                                span.clone(),
                                format!("`Mmio<{reg_name}>` requires `@repr(C)` on `{reg_name}`."),
                            ));
                        }
                        if let Some(finfo) = sinfo.fields.iter().find(|f| f.name == field) {
                            if !finfo.is_pub && sinfo.module_id != self.current_module {
                                self.diagnostics.push(Diagnostic::error(
                                    "E_PRIVATE_FIELD",
                                    span.clone(),
                                    format!("Field `{reg_name}.{field}` is private."),
                                ));
                            }
                            let mut map = HashMap::new();
                            for (tp, arg) in sinfo.type_params.iter().zip(reg_args.iter()) {
                                map.insert(tp.clone(), arg.clone());
                            }
                            let field_ty = finfo.ty.subst(&map);
                            let is_volatile = matches!(&field_ty, Ty::Named { name: fnm, .. } if fnm == "Volatile");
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
                            return field_ty;
                        }
                    }
                }
                self.diagnostics.push(Diagnostic::error(
                    "E_UNKNOWN_FIELD",
                    span.clone(),
                    format!(
                        "Unknown MMIO register field `{field}` on `{}`.",
                        base_ty.display()
                    ),
                ));
                return Ty::Error;
            }
        }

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
                        if !matches!(
                            self.contract_mode,
                            ContractMode::Ensure | ContractMode::Onfail
                        ) {
                            self.diagnostics.push(Diagnostic::error(
                                "E_OLD_OUTSIDE_POSTCONDITION",
                                span.clone(),
                                "`old(...)` is only allowed inside `ensure` and `onfail` clauses.",
                            ));
                        }
                        if args.len() != 1 {
                            self.diagnostics.push(Diagnostic::error(
                                "E_ARITY_MISMATCH",
                                span.clone(),
                                format!("`old(...)` expects 1 argument, found {}.", args.len()),
                            ));
                        }
                        let mut res = Ty::Error;
                        for (i, a) in args.iter().enumerate() {
                            let t = self.check_expr(&a.value, if i == 0 { expected } else { None });
                            self.require_handled_error(&a.value, &a.value.span);
                            if i == 0 {
                                res = t;
                            }
                        }
                        return res;
                    }
                    "forall" | "exists" => {
                        if !self.contract_mode.is_contract() {
                            self.diagnostics.push(Diagnostic::error(
                                "E_QUANTIFIER_OUTSIDE_CONTRACT",
                                span.clone(),
                                format!(
                                    "`{name}(...)` is only allowed inside contract/invariant expressions."
                                ),
                            ));
                        }
                        if args.len() != 2 {
                            self.diagnostics.push(Diagnostic::error(
                                "E_ARITY_MISMATCH",
                                span.clone(),
                                format!("`{name}(...)` expects 2 arguments, found {}.", args.len()),
                            ));
                            for a in args {
                                self.check_expr(&a.value, None);
                                self.require_handled_error(&a.value, &a.value.span);
                            }
                        } else {
                            let rty = self.check_expr(&args[0].value, None);
                            self.require_handled_error(&args[0].value, &args[0].span);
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
                            self.require_handled_error(&args[1].value, &args[1].span);
                            if let Ty::Fn { ret, .. } = pty {
                                self.expect_assignable(
                                    &ret.ty,
                                    &Ty::Prim(PrimTy::Bool),
                                    &args[1].span,
                                );
                            }
                        }
                        return Ty::Prim(PrimTy::Bool);
                    }
                    "size_of" | "align_of" => {
                        if args.len() != 1 {
                            self.diagnostics.push(Diagnostic::error(
                                "E_ARITY_MISMATCH",
                                span.clone(),
                                format!("`{name}(...)` expects 1 argument, found {}.", args.len()),
                            ));
                        }
                        return Ty::Prim(PrimTy::Usize);
                    }
                    "Some" => {
                        if args.len() != 1 {
                            self.diagnostics.push(Diagnostic::error(
                                "E_ARITY_MISMATCH",
                                span.clone(),
                                format!("`Some(...)` expects 1 argument, found {}.", args.len()),
                            ));
                        }
                        let exp_inner = match expected {
                            Some(Ty::Named { name: n, args: a }) if n == "Option" => a.first(),
                            _ => None,
                        };
                        let mut inner = Ty::Error;
                        for (i, a) in args.iter().enumerate() {
                            let t =
                                self.check_expr(&a.value, if i == 0 { exp_inner } else { None });
                            self.require_handled_error(&a.value, &a.value.span);
                            if i == 0 {
                                inner = t;
                            }
                        }
                        return Ty::Named {
                            name: "Option".into(),
                            args: vec![inner],
                        };
                    }
                    "Ok" => {
                        if args.len() != 1 {
                            self.diagnostics.push(Diagnostic::error(
                                "E_ARITY_MISMATCH",
                                span.clone(),
                                format!("`Ok(...)` expects 1 argument, found {}.", args.len()),
                            ));
                        }
                        let mut res = Ty::Error;
                        for (i, a) in args.iter().enumerate() {
                            let t = self.check_expr(&a.value, if i == 0 { expected } else { None });
                            self.require_handled_error(&a.value, &a.value.span);
                            if i == 0 {
                                res = t;
                            }
                        }
                        return res;
                    }
                    "Err" => {
                        if args.len() != 1 {
                            self.diagnostics.push(Diagnostic::error(
                                "E_ARITY_MISMATCH",
                                span.clone(),
                                format!("`Err(...)` expects 1 argument, found {}.", args.len()),
                            ));
                        }
                        let mut res = Ty::Error;
                        for (i, a) in args.iter().enumerate() {
                            let t = self.check_expr(&a.value, None);
                            self.require_handled_error(&a.value, &a.value.span);
                            if i == 0 {
                                res = t;
                            }
                        }
                        return res;
                    }
                    _ => {}
                }

                // Struct positional/named constructor: `Account(id: 1, balance: 0)`
                if let Some(sinfo) = self.symbols.structs.get(name).cloned() {
                    return self.check_struct_ctor(&sinfo, args, expected, span);
                }

                // Inline module function call (sibling in same `mod`), or top-level function call
                if let Some(mod_name) = self.inline_mod_stack.last() {
                    if let Some(finfo) = self
                        .symbols
                        .mod_fns
                        .get(&(mod_name.clone(), name.clone()))
                        .cloned()
                    {
                        return self.check_fn_call(&finfo, None, args, expected, span);
                    }
                }
                if let Some(finfo) = self.symbols.lookup_fn(&self.current_module, name).cloned() {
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
                            if args.len() != payload.len() {
                                self.diagnostics.push(Diagnostic::error(
                                    "E_ARITY_MISMATCH",
                                    span.clone(),
                                    format!(
                                        "Enum variant `{head}.{field}` expects {} argument(s), found {}.",
                                        payload.len(),
                                        args.len()
                                    ),
                                ));
                            }
                            let mut map = HashMap::new();
                            if let Some(Ty::Named {
                                name: en,
                                args: eargs,
                            }) = expected
                            {
                                if en == head {
                                    for (tp, ea) in einfo.type_params.iter().zip(eargs.iter()) {
                                        map.insert(tp.clone(), ea.clone());
                                    }
                                }
                            }
                            for (arg, pty) in args.iter().zip(payload.iter()) {
                                let exp_t = pty.subst(&map);
                                let pass_expected =
                                    !contains_type_param(&exp_t) || matches!(exp_t, Ty::Fn { .. });
                                let got = self.check_expr(
                                    &arg.value,
                                    if pass_expected { Some(&exp_t) } else { None },
                                );
                                self.require_handled_error(&arg.value, &arg.value.span);
                                self.unify_type_params(pty, &got, &mut map);
                                let final_exp = pty.subst(&map);
                                if !contains_type_param(&final_exp) {
                                    self.expect_assignable(&got, &final_exp, &arg.span);
                                }
                            }
                            for arg in args.iter().skip(payload.len()) {
                                self.check_expr(&arg.value, None);
                                self.require_handled_error(&arg.value, &arg.value.span);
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
                        let ret_ty = self.check_fn_call(&minfo, None, args, expected, span);
                        if head == "Shared" && (field == "new" || field == "try_new") {
                            check_type_well_formed(
                                &ret_ty,
                                span,
                                &self.symbols,
                                &mut self.diagnostics,
                            );
                        }
                        return ret_ty;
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
                Ty::IntVar => Some("i64".to_string()),
                Ty::FloatVar => Some("f64".to_string()),
                other => type_head_name(other),
            };
            if let Some(rname) = recv_head {
                if let Some(minfo) = self.symbols.lookup_method(&rname, field).cloned() {
                    return self.check_fn_call(
                        &minfo,
                        Some((base, &recv_ty)),
                        args,
                        expected,
                        span,
                    );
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
        self.require_handled_error(callee, &callee.span);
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
                    format!(
                        "Expected {} argument(s), found {}.",
                        params.len(),
                        args.len()
                    ),
                ));
            }
            for (arg, (mode, pty)) in args.iter().zip(params.iter()) {
                if self.contract_mode.is_contract() && (*mode == ParamMode::Inout || arg.is_inout) {
                    self.diagnostics.push(Diagnostic::error(
                        "E_CONTRACT_IMPURE",
                        arg.span.clone(),
                        "`inout` mutation is not allowed inside a contract expression.",
                    ));
                }
                let got = self.check_expr(&arg.value, Some(pty));
                self.require_handled_error(&arg.value, &arg.value.span);
                if arg.is_inout || *mode == ParamMode::Inout {
                    self.check_place_write_permission(&arg.value, &arg.span, false);
                }
                self.expect_assignable(&got, pty, &arg.span);
            }
            for arg in args.iter().skip(params.len()) {
                self.check_expr(&arg.value, None);
                self.require_handled_error(&arg.value, &arg.value.span);
            }
            self.record_expr_errors(span, ret.errors.clone());
            return ret.ty;
        }

        self.diagnostics.push(Diagnostic::error(
            "E_NOT_CALLABLE",
            span.clone(),
            format!(
                "Expression of type `{}` is not callable.",
                callee_ty.display()
            ),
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
        let mut seen_fields: BTreeSet<String> = BTreeSet::new();
        for (i, arg) in args.iter().enumerate() {
            let field = if let Some(ref fname) = arg.name {
                sinfo.fields.iter().find(|f| &f.name == fname)
            } else {
                sinfo.fields.get(i)
            };
            if let Some(finfo) = field {
                if !seen_fields.insert(finfo.name.clone()) {
                    self.diagnostics.push(Diagnostic::error(
                        "E_DUPLICATE_FIELD",
                        arg.span.clone(),
                        format!(
                            "Duplicate field `{}` in `{}` struct constructor.",
                            finfo.name, sinfo.name
                        ),
                    ));
                }
                let exp_ty = finfo.ty.subst(&subst);
                let pass_expected =
                    !contains_type_param(&exp_ty) || matches!(exp_ty, Ty::Fn { .. });
                let got =
                    self.check_expr(&arg.value, if pass_expected { Some(&exp_ty) } else { None });
                self.require_handled_error(&arg.value, &arg.value.span);
                self.unify_type_params(&finfo.ty, &got, &mut subst);
                let final_exp = finfo.ty.subst(&subst);
                if !contains_type_param(&final_exp) {
                    self.expect_assignable(&got, &final_exp, &arg.span);
                }
            } else if let Some(ref fname) = arg.name {
                if !seen_fields.insert(fname.clone()) {
                    self.diagnostics.push(Diagnostic::error(
                        "E_DUPLICATE_FIELD",
                        arg.span.clone(),
                        format!(
                            "Duplicate field `{fname}` in `{}` struct constructor.",
                            sinfo.name
                        ),
                    ));
                }
                self.check_expr(&arg.value, None);
                self.require_handled_error(&arg.value, &arg.value.span);
                self.diagnostics.push(Diagnostic::error(
                    "E_UNKNOWN_FIELD",
                    arg.span.clone(),
                    format!("Struct `{}` has no field `{fname}`.", sinfo.name),
                ));
            } else {
                self.check_expr(&arg.value, None);
                self.require_handled_error(&arg.value, &arg.value.span);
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
        recv: Option<(&Expr, &Ty)>,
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
        if let Some((rexpr, rty)) = recv {
            self.require_handled_error(rexpr, &rexpr.span);
            let unwrapped_rty = self.unwrap_ref_ty(rty);
            if let Some(first_param) = finfo.params.first() {
                if first_param.is_self {
                    self.unify_type_params(&first_param.ty, &unwrapped_rty, &mut subst);
                    if first_param.mode == ParamMode::Inout {
                        if self.contract_mode.is_contract() {
                            self.diagnostics.push(Diagnostic::error(
                                "E_CONTRACT_IMPURE",
                                span.clone(),
                                format!(
                                    "`inout self` method call `{}` is not allowed inside a contract.",
                                    finfo.name
                                ),
                            ));
                        }
                        let mut emitted_ref_err = false;
                        if Self::is_immutable_ref_ty(rty) {
                            self.diagnostics.push(Diagnostic::error(
                                "E_IMMUTABLE_REF_WRITE",
                                span.clone(),
                                format!(
                                    "Cannot call `inout self` method `{}` through immutable `{}` (use `MutRef`).",
                                    finfo.name,
                                    rty.display()
                                ),
                            ));
                            emitted_ref_err = true;
                        }
                        self.check_place_write_permission(rexpr, span, emitted_ref_err);
                    }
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
                self.check_expr(&arg.value, None);
                self.require_handled_error(&arg.value, &arg.value.span);
                if let Some(ref aname) = arg.name {
                    self.diagnostics.push(Diagnostic::error(
                        "E_UNKNOWN_ARG",
                        arg.span.clone(),
                        format!("Function `{}` has no parameter `{aname}`.", finfo.name),
                    ));
                }
                continue;
            };
            if self.contract_mode.is_contract() && (pinfo.mode == ParamMode::Inout || arg.is_inout)
            {
                self.diagnostics.push(Diagnostic::error(
                    "E_CONTRACT_IMPURE",
                    arg.span.clone(),
                    format!(
                        "`inout` parameter in call to `{}` is not allowed in contracts.",
                        finfo.name
                    ),
                ));
            }
            let exp_ty = pinfo.ty.subst(&subst);
            let pass_expected = !contains_type_param(&exp_ty) || matches!(exp_ty, Ty::Fn { .. });
            let got = self.check_expr(&arg.value, if pass_expected { Some(&exp_ty) } else { None });
            self.require_handled_error(&arg.value, &arg.value.span);
            if arg.is_inout || pinfo.mode == ParamMode::Inout {
                self.check_place_write_permission(&arg.value, &arg.span, false);
            }
            self.unify_type_params(&pinfo.ty, &got, &mut subst);
            let final_exp = pinfo.ty.subst(&subst);
            if !contains_type_param(&final_exp) {
                self.expect_assignable(&got, &final_exp, &arg.span);
            }
        }

        self.record_expr_errors(span, finfo.ret.errors.clone());
        finfo.ret.ty.subst(&subst)
    }

    fn check_try(&mut self, inner: &Expr, expected: Option<&Ty>, span: &Span) -> Ty {
        if self.contract_mode.is_contract() {
            self.diagnostics.push(Diagnostic::error(
                "E_CONTRACT_IMPURE",
                span.clone(),
                "`?` error propagation is not allowed inside a contract expression.",
            ));
        }
        let ok_ty = self.check_expr(inner, expected);
        if ok_ty.is_error() {
            return ok_ty;
        }
        let callee_errs = self.expr_errors_of(inner).unwrap_or_default();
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
        match err_ty {
            Ty::Named { name, .. } => {
                if !self.current_ret.errors.contains(name) {
                    self.diagnostics.push(Diagnostic::error(
                        "E_UNDECLARED_ERROR",
                        span.clone(),
                        format!("Error type `{name}` is not in enclosing function's error set."),
                    ));
                }
            }
            Ty::ErrorUnion(es) => {
                let missing: Vec<&str> = es
                    .difference(&self.current_ret.errors)
                    .map(String::as_str)
                    .collect();
                if !missing.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        "E_UNDECLARED_ERROR",
                        span.clone(),
                        format!(
                            "Error union `{}` includes error(s) `{}` not in enclosing function's error set.",
                            err_ty.display(),
                            missing.join(" | ")
                        ),
                    ));
                }
            }
            _ => {
                self.diagnostics.push(Diagnostic::error(
                    "E_UNDECLARED_ERROR",
                    span.clone(),
                    format!(
                        "`fail` value `{}` is not a declared error enum.",
                        err_ty.display()
                    ),
                ));
            }
        }
    }

    fn check_enum_arm_pattern(
        &mut self,
        ename: &str,
        vname: &str,
        args: Option<&[Pattern]>,
        pat: &Pattern,
        scrut: &MatchScrutinee<'_>,
        covered_variants: &mut BTreeSet<String>,
    ) {
        let variant_exists = if let Some(einfo) = self.symbols.enums.get(ename) {
            if einfo.variants.contains_key(vname) {
                true
            } else {
                self.diagnostics.push(Diagnostic::error(
                    "E_UNKNOWN_VARIANT",
                    pat.span.clone(),
                    format!("Enum `{ename}` has no variant `{vname}`."),
                ));
                false
            }
        } else {
            false
        };

        let all_irref = args.is_none_or(|a| a.iter().all(is_irrefutable_pattern));
        if !scrut.errs.is_empty() {
            self.diagnostics.push(Diagnostic::error(
                "E_TYPE_MISMATCH",
                pat.span.clone(),
                format!(
                    "Pattern `{ename}.{vname}` does not match fallible scrutinee; use `Ok(...)`/`Err(...)`."
                ),
            ));
        } else if let Some(es) = scrut.union_errs {
            if !es.contains(ename) {
                self.diagnostics.push(Diagnostic::error(
                    "E_TYPE_MISMATCH",
                    pat.span.clone(),
                    format!(
                        "Pattern `{ename}.{vname}` does not match error union `{}`.",
                        scrut.ty.display()
                    ),
                ));
            } else if variant_exists && all_irref {
                covered_variants.insert(format!("{ename}.{vname}"));
            }
            if args.is_some() {
                let err_enum_ty = Ty::Named {
                    name: ename.to_string(),
                    args: vec![],
                };
                self.bind_pattern(pat, &err_enum_ty);
            }
        } else if let Some(en) = scrut.enum_name {
            if ename != en {
                self.diagnostics.push(Diagnostic::error(
                    "E_TYPE_MISMATCH",
                    pat.span.clone(),
                    format!("Pattern `{ename}.{vname}` does not match scrutinee enum `{en}`."),
                ));
            } else if variant_exists && all_irref {
                covered_variants.insert(vname.to_string());
            }
            if args.is_some() {
                self.bind_pattern(pat, scrut.ty);
            }
        } else if !scrut.ty.is_error() {
            self.diagnostics.push(Diagnostic::error(
                "E_TYPE_MISMATCH",
                pat.span.clone(),
                format!(
                    "Pattern `{ename}.{vname}` does not match scrutinee of type `{}`.",
                    scrut.ty.display()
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
        let scrut_errs = self.expr_errors_of(scrutinee).unwrap_or_default();
        let scrut_enum_name: Option<&str> = if scrut_errs.is_empty() {
            match &scrut_ty {
                Ty::Named { name, .. } if self.symbols.enums.contains_key(name) => {
                    Some(name.as_str())
                }
                _ => None,
            }
        } else {
            None
        };
        let scrut_union_errs: Option<&BTreeSet<String>> = if scrut_errs.is_empty() {
            match &scrut_ty {
                Ty::ErrorUnion(es) => Some(es),
                _ => None,
            }
        } else {
            None
        };
        let scrut_info = MatchScrutinee {
            ty: &scrut_ty,
            errs: &scrut_errs,
            enum_name: scrut_enum_name,
            union_errs: scrut_union_errs,
        };

        let concrete_expected =
            expected.filter(|t| !has_foreign_type_param(t, &self.current_type_params));
        let mut result_ty: Option<Ty> = None;
        let mut all_never = true;
        let mut has_error_arm = false;
        let mut arm_errs = BTreeSet::new();

        let mut saw_wildcard = false;
        let mut saw_some = false;
        let mut saw_none = false;
        let mut saw_ok = false;
        let mut saw_err_catchall = false;
        let mut saw_true = false;
        let mut saw_false = false;
        let mut covered_variants: BTreeSet<String> = BTreeSet::new();

        for arm in arms {
            self.push_scope();
            match &arm.pattern.kind {
                PatternKind::Ident(name) if name == "_" => {
                    saw_wildcard = true;
                }
                PatternKind::Ident(name) if name == "None" => {
                    if !scrut_errs.is_empty()
                        || (!scrut_ty.is_error()
                            && !matches!(&scrut_ty, Ty::Named { name, .. } if name == "Option"))
                    {
                        self.diagnostics.push(Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            arm.pattern.span.clone(),
                            format!(
                                "Pattern `None` requires an `Option` scrutinee, found `{}`.",
                                scrut_ty.display()
                            ),
                        ));
                    }
                    saw_none = true;
                }
                PatternKind::Ident(_) => {
                    saw_wildcard = true;
                    self.bind_pattern(&arm.pattern, &scrut_ty);
                }
                PatternKind::Tuple(_) => {
                    if is_irrefutable_pattern(&arm.pattern) {
                        saw_wildcard = true;
                    }
                    self.bind_pattern(&arm.pattern, &scrut_ty);
                }
                PatternKind::Bool(b) => {
                    if !scrut_errs.is_empty()
                        || (!scrut_ty.is_error() && scrut_ty != Ty::Prim(PrimTy::Bool))
                    {
                        self.diagnostics.push(Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            arm.pattern.span.clone(),
                            format!(
                                "Boolean pattern `{b}` requires a `bool` scrutinee, found `{}`.",
                                scrut_ty.display()
                            ),
                        ));
                    }
                    if *b {
                        saw_true = true;
                    } else {
                        saw_false = true;
                    }
                }
                PatternKind::Call { path, args } if path.len() == 1 && path[0] == "Some" => {
                    if !scrut_errs.is_empty()
                        || (!scrut_ty.is_error()
                            && !matches!(&scrut_ty, Ty::Named { name, .. } if name == "Option"))
                    {
                        self.diagnostics.push(Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            arm.pattern.span.clone(),
                            format!(
                                "Pattern `Some(...)` requires an `Option` scrutinee, found `{}`.",
                                scrut_ty.display()
                            ),
                        ));
                    }
                    if args.len() == 1 && is_irrefutable_pattern(&args[0]) {
                        saw_some = true;
                    }
                    self.bind_pattern(&arm.pattern, &scrut_ty);
                }
                PatternKind::Call { path, args } if path.len() == 1 && path[0] == "Ok" => {
                    if scrut_errs.is_empty() && !scrut_ty.is_error() {
                        self.diagnostics.push(Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            arm.pattern.span.clone(),
                            format!(
                                "Pattern `Ok(...)` requires a fallible scrutinee, found `{}`.",
                                scrut_ty.display()
                            ),
                        ));
                    }
                    if args.len() == 1 && is_irrefutable_pattern(&args[0]) {
                        saw_ok = true;
                    }
                    if let Some(p) = args.first() {
                        self.bind_pattern(p, &scrut_ty);
                    }
                }
                PatternKind::Call { path, args } if path.len() == 1 && path[0] == "Err" => {
                    if scrut_errs.is_empty() && !scrut_ty.is_error() {
                        self.diagnostics.push(Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            arm.pattern.span.clone(),
                            format!(
                                "Pattern `Err(...)` requires a fallible scrutinee, found `{}`.",
                                scrut_ty.display()
                            ),
                        ));
                    }
                    if let Some(p) = args.first() {
                        match &p.kind {
                            PatternKind::Ident(name) if name != "None" => {
                                saw_err_catchall = true;
                                let err_ty = if scrut_errs.len() == 1 {
                                    Ty::Named {
                                        name: scrut_errs.iter().next().unwrap().clone(),
                                        args: vec![],
                                    }
                                } else if scrut_errs.is_empty() {
                                    Ty::Error
                                } else {
                                    Ty::ErrorUnion(scrut_errs.clone())
                                };
                                self.bind_pattern(p, &err_ty);
                            }
                            PatternKind::Tuple(elems)
                                if elems.iter().all(is_irrefutable_pattern) =>
                            {
                                saw_err_catchall = true;
                                let err_ty = if scrut_errs.len() == 1 {
                                    Ty::Named {
                                        name: scrut_errs.iter().next().unwrap().clone(),
                                        args: vec![],
                                    }
                                } else if scrut_errs.is_empty() {
                                    Ty::Error
                                } else {
                                    Ty::ErrorUnion(scrut_errs.clone())
                                };
                                self.bind_pattern(p, &err_ty);
                            }
                            PatternKind::Path(segs) if segs.len() == 2 => {
                                let (ename, vname) = (&segs[0], &segs[1]);
                                if !scrut_errs.is_empty() && !scrut_errs.contains(ename) {
                                    self.diagnostics.push(Diagnostic::error(
                                        "E_TYPE_MISMATCH",
                                        p.span.clone(),
                                        format!(
                                            "Error pattern `{ename}.{vname}` does not belong to scrutinee error set `{}`.",
                                            scrut_errs.iter().cloned().collect::<Vec<_>>().join(" | ")
                                        ),
                                    ));
                                }
                                if let Some(einfo) = self.symbols.enums.get(ename) {
                                    if !einfo.variants.contains_key(vname) {
                                        self.diagnostics.push(Diagnostic::error(
                                            "E_UNKNOWN_VARIANT",
                                            p.span.clone(),
                                            format!("Enum `{ename}` has no variant `{vname}`."),
                                        ));
                                    } else if scrut_errs.contains(ename) {
                                        covered_variants.insert(format!("{ename}.{vname}"));
                                    }
                                }
                            }
                            PatternKind::Call {
                                path: epath,
                                args: eargs,
                            } if epath.len() == 2 => {
                                let (ename, vname) = (&epath[0], &epath[1]);
                                if !scrut_errs.is_empty() && !scrut_errs.contains(ename) {
                                    self.diagnostics.push(Diagnostic::error(
                                        "E_TYPE_MISMATCH",
                                        p.span.clone(),
                                        format!(
                                            "Error pattern `{ename}.{vname}(...)` does not belong to scrutinee error set `{}`.",
                                            scrut_errs.iter().cloned().collect::<Vec<_>>().join(" | ")
                                        ),
                                    ));
                                }
                                if let Some(einfo) = self.symbols.enums.get(ename) {
                                    if !einfo.variants.contains_key(vname) {
                                        self.diagnostics.push(Diagnostic::error(
                                            "E_UNKNOWN_VARIANT",
                                            p.span.clone(),
                                            format!("Enum `{ename}` has no variant `{vname}`."),
                                        ));
                                    } else if scrut_errs.contains(ename)
                                        && eargs.iter().all(is_irrefutable_pattern)
                                    {
                                        covered_variants.insert(format!("{ename}.{vname}"));
                                    }
                                }
                                let err_enum_ty = Ty::Named {
                                    name: ename.clone(),
                                    args: vec![],
                                };
                                self.bind_pattern(p, &err_enum_ty);
                            }
                            _ => {}
                        }
                    }
                }
                PatternKind::Path(segs) if segs.len() == 2 => {
                    self.check_enum_arm_pattern(
                        &segs[0],
                        &segs[1],
                        None,
                        &arm.pattern,
                        &scrut_info,
                        &mut covered_variants,
                    );
                }
                PatternKind::Call { path, args } if path.len() == 2 => {
                    self.check_enum_arm_pattern(
                        &path[0],
                        &path[1],
                        Some(args),
                        &arm.pattern,
                        &scrut_info,
                        &mut covered_variants,
                    );
                }
                _ => {
                    self.bind_pattern(&arm.pattern, &scrut_ty);
                }
            }

            let hint = result_ty.as_ref().or(expected);
            let arm_ty = match &arm.body {
                ArmBody::Expr(e) => {
                    let t = self.check_expr(e, hint);
                    if let Some(es) = self.expr_errors_of(e) {
                        arm_errs.extend(es);
                    }
                    t
                }
                ArmBody::Fail(e) => {
                    if self.contract_mode.is_contract() {
                        self.diagnostics.push(Diagnostic::error(
                            "E_CONTRACT_IMPURE",
                            arm.span.clone(),
                            "`fail` is not allowed inside a contract expression.",
                        ));
                    }
                    let et = self.check_expr(e, None);
                    self.check_error_membership(&et, &e.span);
                    Ty::Prim(PrimTy::Never)
                }
                ArmBody::Return(opt) => {
                    if self.contract_mode.is_contract() {
                        self.diagnostics.push(Diagnostic::error(
                            "E_CONTRACT_IMPURE",
                            arm.span.clone(),
                            "`return` is not allowed inside a contract expression.",
                        ));
                    }
                    self.check_return_value(opt.as_ref(), &arm.span);
                    Ty::Prim(PrimTy::Never)
                }
                ArmBody::Break | ArmBody::Continue => Ty::Prim(PrimTy::Never),
            };
            self.pop_scope();

            if !arm_ty.is_never() {
                all_never = false;
            }
            if arm_ty.is_error() {
                has_error_arm = true;
            } else if !arm_ty.is_never() {
                if let Some(ref prev) = result_ty {
                    result_ty = Some(self.expect_common_type(prev, &arm_ty, &arm.span));
                } else {
                    if let Some(exp) = concrete_expected {
                        self.expect_assignable(&arm_ty, exp, &arm.span);
                    }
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
            } else if scrut_ty == Ty::Prim(PrimTy::Bool) {
                if !(saw_true && saw_false) {
                    self.diagnostics.push(Diagnostic::error(
                        "E_MATCH_NON_EXHAUSTIVE",
                        span.clone(),
                        "Non-exhaustive `match` on `bool`: must cover both `true` and `false`.",
                    ));
                }
            } else if let Ty::ErrorUnion(es) = &scrut_ty {
                let mut missing = Vec::new();
                for ename in es {
                    if let Some(einfo) = self.symbols.enums.get(ename) {
                        for v in einfo.variants.keys() {
                            let key = format!("{ename}.{v}");
                            if !covered_variants.contains(&key) {
                                missing.push(key);
                            }
                        }
                    }
                }
                if !missing.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        "E_MATCH_NON_EXHAUSTIVE",
                        span.clone(),
                        format!(
                            "Non-exhaustive `match` on error union `{}`; missing variant(s): {}.",
                            scrut_ty.display(),
                            missing.join(", ")
                        ),
                    ));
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
                } else {
                    self.diagnostics.push(Diagnostic::error(
                        "E_MATCH_NON_EXHAUSTIVE",
                        span.clone(),
                        format!(
                            "Non-exhaustive `match` on `{}`: add a wildcard `_` or binding catch-all arm.",
                            scrut_ty.display()
                        ),
                    ));
                }
            } else if !scrut_ty.is_error() && !scrut_ty.is_never() {
                self.diagnostics.push(Diagnostic::error(
                    "E_MATCH_NON_EXHAUSTIVE",
                    span.clone(),
                    format!(
                        "Non-exhaustive `match` on `{}`: add a wildcard `_` or binding catch-all arm.",
                        scrut_ty.display()
                    ),
                ));
            }
        }

        self.record_expr_errors(span, arm_errs);
        if !arms.is_empty() && all_never && expected.is_none() {
            return Ty::Prim(PrimTy::Never);
        }
        result_ty
            .or(if has_error_arm { Some(Ty::Error) } else { None })
            .or_else(|| concrete_expected.cloned())
            .unwrap_or(Ty::Prim(PrimTy::Unit))
    }

    fn refine_literal_ty(existing: &mut Ty, act: &Ty) {
        match (existing, act) {
            (ex @ Ty::IntVar, Ty::Prim(p)) if p.is_int() => *ex = act.clone(),
            (ex @ Ty::FloatVar, Ty::Prim(p)) if p.is_float() => *ex = act.clone(),
            (ex @ Ty::StrLit, Ty::Prim(PrimTy::StaticStr | PrimTy::Str | PrimTy::String)) => {
                *ex = act.clone()
            }
            (Ty::Named { name: n1, args: a1 }, Ty::Named { name: n2, args: a2 })
                if n1 == n2 && a1.len() == a2.len() =>
            {
                for (e, a) in a1.iter_mut().zip(a2.iter()) {
                    Self::refine_literal_ty(e, a);
                }
            }
            (Ty::Tuple(t1), Ty::Tuple(t2)) if t1.len() == t2.len() => {
                for (e, a) in t1.iter_mut().zip(t2.iter()) {
                    Self::refine_literal_ty(e, a);
                }
            }
            (Ty::Array(e1, n1), Ty::Array(e2, n2)) if n1 == n2 => {
                Self::refine_literal_ty(e1, e2);
            }
            (Ty::Range(e1), Ty::Range(e2)) => {
                Self::refine_literal_ty(e1, e2);
            }
            _ => {}
        }
    }

    fn unify_type_params(&self, pattern: &Ty, actual: &Ty, map: &mut HashMap<String, Ty>) {
        if actual.is_error() || matches!(actual, Ty::TypeParam(s) if s == "_") {
            return;
        }
        match (pattern, actual) {
            (Ty::TypeParam(tp), act) => {
                if tp == "_" {
                    return;
                }
                match map.get_mut(tp) {
                    Some(existing) => Self::refine_literal_ty(existing, act),
                    None => {
                        map.insert(tp.clone(), act.clone());
                    }
                }
            }
            (Ty::Named { name: n1, args: a1 }, Ty::Named { name: n2, args: a2 })
                if n1 == n2 && a1.len() == a2.len() =>
            {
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
                Ty::Fn {
                    params: p1,
                    ret: r1,
                    ..
                },
                Ty::Fn {
                    params: p2,
                    ret: r2,
                    ..
                },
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
            Ty::Tuple(elems) => {
                Ty::Tuple(elems.iter().map(|e| self.default_literal_ty(e)).collect())
            }
            Ty::Array(elem, len) => Ty::Array(Box::new(self.default_literal_ty(elem)), *len),
            Ty::Range(inner) => Ty::Range(Box::new(self.default_literal_ty(inner))),
            Ty::Named { name, args } => Ty::Named {
                name: name.clone(),
                args: args.iter().map(|a| self.default_literal_ty(a)).collect(),
            },
            other => other.clone(),
        }
    }

    fn common_type(&self, a: &Ty, b: &Ty) -> Option<Ty> {
        if a.is_error() || b.is_error() {
            return Some(Ty::Error);
        }
        if a.is_never() {
            return Some(b.clone());
        }
        if b.is_never() {
            return Some(a.clone());
        }
        if a == b {
            return Some(a.clone());
        }
        match (a, b) {
            (Ty::TypeParam(s), other) | (other, Ty::TypeParam(s)) if s == "_" => {
                Some(other.clone())
            }
            (Ty::IntVar, Ty::Prim(p)) | (Ty::Prim(p), Ty::IntVar) if p.is_int() => {
                Some(Ty::Prim(*p))
            }
            (Ty::FloatVar, Ty::Prim(p)) | (Ty::Prim(p), Ty::FloatVar) if p.is_float() => {
                Some(Ty::Prim(*p))
            }
            (Ty::StrLit, Ty::Prim(p @ (PrimTy::StaticStr | PrimTy::Str | PrimTy::String)))
            | (Ty::Prim(p @ (PrimTy::StaticStr | PrimTy::Str | PrimTy::String)), Ty::StrLit) => {
                Some(Ty::Prim(*p))
            }
            (Ty::Prim(PrimTy::StaticStr), Ty::Prim(PrimTy::Str))
            | (Ty::Prim(PrimTy::Str), Ty::Prim(PrimTy::StaticStr)) => Some(Ty::Prim(PrimTy::Str)),
            (Ty::Named { name: n1, args: a1 }, Ty::Named { name: n2, args: a2 })
                if n1 == n2 && a1.len() == a2.len() =>
            {
                let mut unified = Vec::with_capacity(a1.len());
                for (x, y) in a1.iter().zip(a2.iter()) {
                    unified.push(self.common_type(x, y)?);
                }
                Some(Ty::Named {
                    name: n1.clone(),
                    args: unified,
                })
            }
            (Ty::Tuple(t1), Ty::Tuple(t2)) if t1.len() == t2.len() => {
                let mut unified = Vec::with_capacity(t1.len());
                for (x, y) in t1.iter().zip(t2.iter()) {
                    unified.push(self.common_type(x, y)?);
                }
                Some(Ty::Tuple(unified))
            }
            (Ty::Array(e1, n1), Ty::Array(e2, n2)) if n1 == n2 => self
                .common_type(e1, e2)
                .map(|elem| Ty::Array(Box::new(elem), *n1)),
            (Ty::Range(r1), Ty::Range(r2)) => {
                self.common_type(r1, r2).map(|r| Ty::Range(Box::new(r)))
            }
            (Ty::Array(g, _), Ty::Named { name, args })
            | (Ty::Named { name, args }, Ty::Array(g, _))
                if name == "Slice" && args.len() == 1 =>
            {
                self.common_type(g, &args[0]).map(|elem| Ty::Named {
                    name: "Slice".into(),
                    args: vec![elem],
                })
            }
            (
                Ty::Fn {
                    params: p1,
                    ret: r1,
                    uses: u1,
                },
                Ty::Fn {
                    params: p2,
                    ret: r2,
                    uses: u2,
                },
            ) if p1.len() == p2.len()
                && p1.iter().zip(p2.iter()).all(|((m1, _), (m2, _))| m1 == m2) =>
            {
                let mut params = Vec::with_capacity(p1.len());
                for ((m, t1), (_, t2)) in p1.iter().zip(p2.iter()) {
                    if t1 == t2 || (self.is_assignable(t1, t2) && !is_placeholder_ty(t1)) {
                        params.push((*m, t1.clone()));
                    } else if self.is_assignable(t2, t1) {
                        params.push((*m, t2.clone()));
                    } else {
                        return None;
                    }
                }
                let ret_ty = self.common_type(&r1.ty, &r2.ty)?;
                let mut errors = r1.errors.clone();
                errors.extend(r2.errors.iter().cloned());
                let mut uses = u1.clone();
                for u in u2 {
                    if !uses.contains(u) {
                        uses.push(u.clone());
                    }
                }
                Some(Ty::Fn {
                    params,
                    ret: Box::new(RetTy { ty: ret_ty, errors }),
                    uses,
                })
            }
            _ => None,
        }
    }

    fn expect_common_type(&mut self, a: &Ty, b: &Ty, span: &Span) -> Ty {
        if let Some(common) = self.common_type(a, b) {
            return common;
        }
        self.diagnostics.push(
            Diagnostic::error(
                "E_TYPE_MISMATCH",
                span.clone(),
                format!(
                    "Type mismatch: incompatible types `{}` and `{}`.",
                    a.display(),
                    b.display()
                ),
            )
            .with_context("expected", JsonValue::Str(a.display()))
            .with_context("found", JsonValue::Str(b.display())),
        );
        a.clone()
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
            (Ty::Named { name: n1, args: a1 }, Ty::Named { name: n2, args: a2 })
                if n1 == n2 && a1.len() == a2.len() =>
            {
                a1.iter().zip(a2.iter()).all(|(x, y)| {
                    matches!(x, Ty::TypeParam(s) if s == "_") || self.is_assignable(x, y)
                })
            }
            (Ty::Tuple(g), Ty::Tuple(e)) if g.len() == e.len() => g
                .iter()
                .zip(e.iter())
                .all(|(x, y)| self.is_assignable(x, y)),
            (Ty::Array(g, n), Ty::Array(e, m)) if n == m => self.is_assignable(g, e),
            (Ty::Array(g, _), Ty::Named { name, args }) if name == "Slice" => {
                args.first().is_some_and(|e| self.is_assignable(g, e))
            }
            (
                Ty::Fn {
                    params: gp,
                    ret: gr,
                    ..
                },
                Ty::Fn {
                    params: ep,
                    ret: er,
                    ..
                },
            ) if gp.len() == ep.len() => {
                gp.iter()
                    .zip(ep.iter())
                    .all(|((gm, gt), (em, et))| gm == em && self.is_assignable(et, gt))
                    && self.is_assignable(&gr.ty, &er.ty)
                    && gr.errors.is_subset(&er.errors)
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

fn has_foreign_type_param(ty: &Ty, in_scope: &[String]) -> bool {
    match ty {
        Ty::TypeParam(name) => name != "_" && !in_scope.contains(name),
        Ty::Named { args, .. } => args.iter().any(|a| has_foreign_type_param(a, in_scope)),
        Ty::Tuple(elems) => elems.iter().any(|e| has_foreign_type_param(e, in_scope)),
        Ty::Array(elem, _) | Ty::Range(elem) => has_foreign_type_param(elem, in_scope),
        Ty::Fn { params, ret, .. } => {
            params
                .iter()
                .any(|(_, t)| has_foreign_type_param(t, in_scope))
                || has_foreign_type_param(&ret.ty, in_scope)
        }
        _ => false,
    }
}

fn is_placeholder_ty(ty: &Ty) -> bool {
    matches!(ty, Ty::IntVar | Ty::FloatVar | Ty::StrLit)
        || matches!(ty, Ty::TypeParam(s) if s == "_")
}

fn block_contains_break(block: &Block) -> bool {
    block.stmts.iter().any(|stmt| match &stmt.kind {
        StmtKind::Break => true,
        StmtKind::With { body, .. } => block_contains_break(body),
        StmtKind::Expr(e) => expr_contains_break(e),
        _ => false,
    })
}

fn expr_contains_break(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::If {
            then_block,
            else_branch,
            ..
        } => {
            block_contains_break(then_block)
                || else_branch.as_deref().is_some_and(expr_contains_break)
        }
        ExprKind::Match { arms, .. } => arms.iter().any(|arm| match &arm.body {
            ArmBody::Break => true,
            ArmBody::Expr(e) => expr_contains_break(e),
            _ => false,
        }),
        ExprKind::Block(b) | ExprKind::Unsafe(b) | ExprKind::Comptime(b) => block_contains_break(b),
        _ => false,
    }
}

fn is_irrefutable_pattern(pat: &Pattern) -> bool {
    match &pat.kind {
        PatternKind::Ident(name) => name != "None",
        PatternKind::Tuple(elems) => elems.iter().all(is_irrefutable_pattern),
        PatternKind::Error => true,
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
        assert!(r_bad
            .diagnostics
            .iter()
            .any(|d| d.code == "E_TYPE_MISMATCH"));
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
            CheckUnit {
                module_id: "a",
                file: &pa.file,
            },
            CheckUnit {
                module_id: "b",
                file: &pb.file,
            },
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

    #[test]
    fn enum_variant_ctor_arity_types_and_generic_pattern_subst() {
        let ok = r#"
pub enum Tree<T> {
    Leaf(T),
    Node(T, T),
}
pub fn sum_tree(t: Tree<u64>, one: u64, two: u64) -> u64 {
    let a: Tree<u64> = Tree.Leaf(42)
    let b = Tree.Node(one, two)
    return match t {
        Tree.Leaf(x) => x + 1,
        Tree.Node(l, r) => l + r,
    }
}
"#;
        let p_ok = parse_file("tree_ok.faro", ok);
        assert!(p_ok.diagnostics.is_empty(), "{:?}", p_ok.diagnostics);
        let r_ok = check_single_file("tree_ok.faro", &p_ok.file);
        assert!(r_ok.diagnostics.is_empty(), "{:#?}", r_ok.diagnostics);

        let bad = r#"
pub enum Tree<T> {
    Leaf(T),
    Node(T, T),
}
pub fn bad(one: u64, two: u64) {
    let a: Tree<u64> = Tree.Leaf(one, two)
    let b: Tree<u64> = Tree.Leaf("oops")
    let c = Tree.Node(one, "oops")
}
"#;
        let p_bad = parse_file("tree_bad.faro", bad);
        assert!(p_bad.diagnostics.is_empty(), "{:?}", p_bad.diagnostics);
        let r_bad = check_single_file("tree_bad.faro", &p_bad.file);
        let codes: Vec<&str> = r_bad.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_ARITY_MISMATCH"), "{codes:?}");
        assert_eq!(
            codes.iter().filter(|&&c| c == "E_TYPE_MISMATCH").count(),
            2,
            "{codes:?}"
        );
    }

    #[test]
    fn generic_closure_inference_closure_return_and_fn_variance() {
        let ok = r#"
pub enum ErrA { A }
pub enum ErrB { B }
pub struct Item { pub id: u64 }
pub fn map<T, U>(xs: Slice<T>, f: fn(T) -> U) -> Vec<U> uses [Alloc] {
    let out: Vec<U> = Vec.new()
    return out
}
pub fn take_str(s: str) -> u64 { return 1 }
pub fn take_static(s: static str) -> u64 { return 1 }
pub fn helper_a(x: u64) -> u64 ! ErrA { return x }
pub fn helper_ab(x: u64) -> u64 ! ErrA | ErrB { return x }

pub fn test_ok(xs: Slice<Item>) -> Vec<u64> uses [Alloc] {
    let ids: Vec<u64> = map(xs, |x| x.id)
    let f_contra: fn(static str) -> u64 = take_str
    let f_err_sub: fn(u64) -> u64 ! ErrA | ErrB = helper_a
    let f_ret_ok: fn(u64) -> str = |x| {
        if x > 0 { return "pos" }
        return "zero"
    }
    let inf: Vec<u64> = map(xs, |x| {
        if x.id > 0 { return x.id }
        return 0
    })
    return ids
}
"#;
        let p_ok = parse_file("fn_ok.faro", ok);
        assert!(p_ok.diagnostics.is_empty(), "{:?}", p_ok.diagnostics);
        let r_ok = check_single_file("fn_ok.faro", &p_ok.file);
        assert!(r_ok.diagnostics.is_empty(), "{:#?}", r_ok.diagnostics);

        let bad = r#"
pub enum ErrA { A }
pub enum ErrB { B }
pub struct Item { pub id: u64 }
pub fn map<T, U>(xs: Slice<T>, f: fn(T) -> U) -> Vec<U> uses [Alloc] {
    let out: Vec<U> = Vec.new()
    return out
}
pub fn take_static(s: static str) -> u64 { return 1 }
pub fn helper_ab(x: u64) -> u64 ! ErrA | ErrB { return x }

pub fn test_bad(xs: Slice<Item>) -> str uses [Alloc] {
    let wrong_map: Vec<str> = map(xs, |x| x.id)
    let bad_ret: fn(u64) -> u64 = |x| { return "not_u64" }
    let bad_contra: fn(str) -> u64 = take_static
    let bad_err: fn(u64) -> u64 ! ErrA = helper_ab
    return "done"
}
"#;
        let p_bad = parse_file("fn_bad.faro", bad);
        assert!(p_bad.diagnostics.is_empty(), "{:?}", p_bad.diagnostics);
        let r_bad = check_single_file("fn_bad.faro", &p_bad.file);
        let codes: Vec<&str> = r_bad.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(
            codes.iter().filter(|&&c| c == "E_TYPE_MISMATCH").count(),
            4,
            "{:#?}",
            r_bad.diagnostics
        );
    }

    #[test]
    fn checks_functions_inside_inline_mod_blocks() {
        let src = r#"
mod math {
    pub fn helper(x: u64) -> u64 {
        return x + 1
    }
    pub fn ok(x: u64) -> u64 {
        return helper(x)
    }
    pub fn bad(x: u32) -> u64 {
        return x
    }
}
"#;
        let parsed = parse_file("mod_fns.faro", src);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let res = check_single_file("mod_fns.faro", &parsed.file);
        assert_eq!(res.diagnostics.len(), 1, "{:#?}", res.diagnostics);
        assert_eq!(res.diagnostics[0].code, "E_TYPE_MISMATCH");
    }

    #[test]
    fn enforces_place_write_permissions_and_immutable_ref_writes() {
        let mod_a = r#"
pub struct Acc {
    pub balance: u64,
    pub items: Vec<u64>,
}
impl Acc {
    pub fn bump(inout self) {
        self.balance = self.balance + 1
    }
}
pub fn test_ref_immut(r: Ref<Acc>, inout mr: MutRef<Acc>) {
    mr.balance = 10
    mr.bump()
    r.balance = 10
    r.bump()
}
"#;
        let mod_b = r#"
pub fn mutate(inout x: u64) {
    x = x + 1
}
pub fn bad_cross_mod(inout a: Acc) {
    a.items[0] = 1
    mutate(inout a.balance)
}
"#;
        let pa = parse_file("a.faro", mod_a);
        let pb = parse_file("b.faro", mod_b);
        assert!(pa.diagnostics.is_empty(), "{:?}", pa.diagnostics);
        assert!(pb.diagnostics.is_empty(), "{:?}", pb.diagnostics);
        let res = check_files(&[
            CheckUnit {
                module_id: "a",
                file: &pa.file,
            },
            CheckUnit {
                module_id: "b",
                file: &pb.file,
            },
        ]);
        let codes: Vec<&str> = res.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(
            codes
                .iter()
                .filter(|&&c| c == "E_IMMUTABLE_REF_WRITE")
                .count(),
            2,
            "{:#?}",
            res.diagnostics
        );
        assert_eq!(
            codes
                .iter()
                .filter(|&&c| c == "E_PUB_FIELD_READONLY")
                .count(),
            2,
            "{:#?}",
            res.diagnostics
        );
    }

    #[test]
    fn contract_purity_error_union_payload_err_patterns_and_let_error_tracking() {
        let src = r#"
pub enum ErrA { A }
pub enum ErrB { B }
pub enum MyErr {
    Code(u32),
    Msg(static str),
}
pub struct Counter { pub n: u64 }
impl Counter {
    pub fn inc(inout self) -> bool {
        self.n = self.n + 1
        return true
    }
}
pub fn multi() -> u64 ! ErrA | ErrB {
    return 1
}
pub fn with_payload() -> u64 ! MyErr {
    return 1
}

pub fn impure_contracts(inout c: Counter, x: u64) -> u64 ! ErrA
contract {
    require c.inc()
    require match x { 0 => fail ErrA.A, _ => true }
    require match x { 0 => return 0, _ => true }
} {
    return x
}

pub fn ok_errors() -> u64 ! ErrA | ErrB {
    let r = multi()
    let a = match r {
        Ok(v) => v,
        Err(e) => fail e,
    }
    return match multi() {
        Ok(v) => v,
        Err(e) => fail e,
    }
}

pub fn bad_errors() -> u64 ! ErrA {
    let r = multi()
    let _x = r?
    return match multi() {
        Ok(v) => v,
        Err(e) => fail e,
    }
}

pub fn payload_ok() -> u64 {
    return match with_payload() {
        Ok(v) => v,
        Err(MyErr.Code(c)) => u64.from_u32(c),
        Err(MyErr.Msg(_)) => 0,
    }
}

pub fn payload_bad() -> str {
    return match with_payload() {
        Ok(_) => "ok",
        Err(MyErr.Code(c)) => c,
        Err(MyErr.Msg(s)) => s,
    }
}
"#;
        let parsed = parse_file("err_contract.faro", src);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let res = check_single_file("err_contract.faro", &parsed.file);
        let codes: Vec<&str> = res.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(
            codes.iter().filter(|&&c| c == "E_CONTRACT_IMPURE").count(),
            3,
            "{:#?}",
            res.diagnostics
        );
        assert!(codes.contains(&"E_ERROR_NOT_SUBSET"), "{codes:?}");
        assert!(codes.contains(&"E_UNDECLARED_ERROR"), "{codes:?}");
        assert!(codes.contains(&"E_TYPE_MISMATCH"), "{codes:?}");
        assert_eq!(res.diagnostics.len(), 6, "{:#?}", res.diagnostics);
    }

    #[test]
    fn array_contextual_typing_hex_repeat_no_vec_coerce_and_symmetric_ops() {
        let ok = r#"
pub fn ok(c: bool, x: u32, s: str, opt: Option<u32>) -> bool uses [Alloc] {
    let ss: static Slice<u16> = [1, 2]
    let sl: Slice<u32> = [1, 2]
    let msl: MutSlice<u8> = [1, 2]
    let v: Vec<u32> = [1, 2]
    let arr: [u32; 2] = [1, x]
    let buf: [u8; 16] = [0; 0x10]
    let b1: bool = "hi" == s
    let b2: bool = None == opt
    let y: u32 = if c { 1 } else { x }
    let z: u32 = match c { true => 1, false => x }
    return b1 && b2
}
"#;
        let p_ok = parse_file("arr_ok.faro", ok);
        assert!(p_ok.diagnostics.is_empty(), "{:?}", p_ok.diagnostics);
        let r_ok = check_single_file("arr_ok.faro", &p_ok.file);
        assert!(r_ok.diagnostics.is_empty(), "{:#?}", r_ok.diagnostics);

        let bad = r#"
pub fn bad(x: u32) uses [Alloc] {
    let arr_fixed = [x, x]
    let v: Vec<u32> = arr_fixed
    let bad_lit: [i64; 2] = [1, x]
    let bad_hex: [u8; 8] = [0; 0x10]
}
"#;
        let p_bad = parse_file("arr_bad.faro", bad);
        assert!(p_bad.diagnostics.is_empty(), "{:?}", p_bad.diagnostics);
        let r_bad = check_single_file("arr_bad.faro", &p_bad.file);
        let codes: Vec<&str> = r_bad.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(
            codes.iter().filter(|&&c| c == "E_TYPE_MISMATCH").count(),
            3,
            "{:#?}",
            r_bad.diagnostics
        );
    }

    #[test]
    fn mmio_ref_projection_generic_subst_and_private_field() {
        let mod_a = r#"
@repr(C)
pub struct Regs<T> {
    pub data: Volatile<T>,
    secret: Volatile<u8>,
}
pub fn read_through_refs(r: Ref<Mmio<Regs<u32>>>, mr: MutRef<Mmio<Regs<u32>>>) -> u32 uses [Hardware] {
    let a: u32 = r.data.read()
    let b: u32 = mr.data.read()
    return a + b
}
"#;
        let mod_b = r#"
pub fn read_priv(regs: Mmio<Regs<u8>>) -> u8 uses [Hardware] {
    return regs.secret.read()
}
"#;
        let pa = parse_file("mmio_a.faro", mod_a);
        let pb = parse_file("mmio_b.faro", mod_b);
        assert!(pa.diagnostics.is_empty(), "{:?}", pa.diagnostics);
        assert!(pb.diagnostics.is_empty(), "{:?}", pb.diagnostics);
        let res = check_files(&[
            CheckUnit {
                module_id: "a",
                file: &pa.file,
            },
            CheckUnit {
                module_id: "b",
                file: &pb.file,
            },
        ]);
        assert_eq!(res.diagnostics.len(), 1, "{:#?}", res.diagnostics);
        assert_eq!(res.diagnostics[0].code, "E_PRIVATE_FIELD");
    }

    #[test]
    fn try_propagates_expected_and_unify_refines_vars_and_skips_wildcard() {
        let src = r#"
pub enum MyErr { Fail }
pub fn make_vec<T>() -> Vec<T> ! MyErr uses [Alloc] {
    let v: Vec<T> = Vec.new()
    return v
}
pub fn pick<T>(a: T, b: T) -> T { return a }
pub fn unwrap_or<T>(opt: Option<T>, default: T) -> T {
    return match opt {
        Some(v) => v,
        None => default,
    }
}
pub fn test_unify(s: str, u: u32) -> Vec<u8> ! MyErr uses [Alloc] {
    let v: Vec<u8> = make_vec()?
    let x: u32 = pick(1, u)
    let y: u32 = unwrap_or(None, u)
    let z: str = pick("hi", s)
    return v
}
"#;
        let parsed = parse_file("try_unify.faro", src);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let res = check_single_file("try_unify.faro", &parsed.file);
        assert!(res.diagnostics.is_empty(), "{:#?}", res.diagnostics);
    }

    #[test]
    fn match_exhaustiveness_inner_patterns_enum_mismatch_bool_and_never() {
        let src = r#"
pub enum Color { Red, Blue }
pub enum Other { A }

pub fn bad_some(opt: Option<u64>) -> u64 {
    return match opt {
        Some(1) => 1,
        None => 0,
    }
}
pub fn bad_enum(c: Color) -> u64 {
    return match c {
        Other.A => 1,
        Color.Red => 2,
    }
}
pub fn bad_bool(b: bool) -> u64 {
    return match b {
        true => 1,
    }
}
pub fn never_arms(b: bool) -> u64 {
    let x: u64 = match b {
        true => return 1,
        false => return 2,
    }
    return x
}
"#;
        let parsed = parse_file("match_exh.faro", src);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let res = check_single_file("match_exh.faro", &parsed.file);
        let codes: Vec<&str> = res.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(
            codes
                .iter()
                .filter(|&&c| c == "E_MATCH_NON_EXHAUSTIVE")
                .count(),
            3,
            "{:#?}",
            res.diagnostics
        );
        assert_eq!(
            codes.iter().filter(|&&c| c == "E_TYPE_MISMATCH").count(),
            1,
            "{:#?}",
            res.diagnostics
        );
        assert_eq!(res.diagnostics.len(), 4, "{:#?}", res.diagnostics);
    }

    #[test]
    fn predeclared_call_arity_and_duplicate_struct_ctor_fields() {
        let src = r#"
pub struct Pair { pub a: u64, pub b: u64 }
pub fn f(x: u64) -> u64
contract {
    require forall(0..3)
    require exists(0..3)
    ensure old(x, x) == x
} {
    let p = Pair(a: 1, a: 2)
    let o = Some()
    let k = Ok(1, 2)
    let e = Err()
    let s = size_of()
    let al = align_of(u8, u16)
    return x
}
"#;
        let parsed = parse_file("arity_dup.faro", src);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let res = check_single_file("arity_dup.faro", &parsed.file);
        let codes: Vec<&str> = res.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(
            codes.iter().filter(|&&c| c == "E_ARITY_MISMATCH").count(),
            8,
            "{:#?}",
            res.diagnostics
        );
        assert_eq!(
            codes.iter().filter(|&&c| c == "E_DUPLICATE_FIELD").count(),
            1,
            "{:#?}",
            res.diagnostics
        );
        assert_eq!(res.diagnostics.len(), 9, "{:#?}", res.diagnostics);
    }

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
    fn rejects_try_on_infallible() {
        let src = r#"
pub enum E1 { A }

pub fn infallible() -> u64 { return 1 }
pub fn bad_try_call() -> u64 ! E1 {
    return infallible()?
}
pub fn bad_try_in_infallible() -> u64 {
    return infallible()?
}
pub fn bad_try_lit() -> u64 ! E1 {
    return (1 + 2)?
}
"#;
        let parsed = parse_file("try_infallible.faro", src);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let res = check_single_file("try_infallible.faro", &parsed.file);
        let codes: Vec<&str> = res.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(
            codes
                .iter()
                .filter(|&&c| c == "E_TRY_ON_INFALLIBLE")
                .count(),
            3,
            "{:#?}",
            res.diagnostics
        );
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

    #[test]
    fn enforces_unhandled_error_and_exposes_expr_errors_and_result_eq() {
        let ok_src = r#"
pub enum DbErr { NotFound, Timeout }
pub enum ApiErr { UserNotFound }
pub struct OrderId { pub raw: u64 }

pub fn create_order() -> OrderId ! ApiErr | DbErr {
    return OrderId(raw: 1)
}
pub fn may_bool() -> bool ! ApiErr {
    return true
}

pub fn ok_cases() -> OrderId ! ApiErr | DbErr {
    let r = create_order()
    assert(r == Err(ApiErr.UserNotFound))
    assert(Err(DbErr.Timeout) == r)
    assert(r != Ok(OrderId(raw: 2)))
    assert(Ok(OrderId(raw: 1)) != r)
    let b = may_bool()
    assert(b == Ok(true))
    return r?
}
"#;
        let p_ok = parse_file("err_ok.faro", ok_src);
        assert!(p_ok.diagnostics.is_empty(), "{:?}", p_ok.diagnostics);
        let r_ok = check_single_file("err_ok.faro", &p_ok.file);
        assert!(r_ok.diagnostics.is_empty(), "{:#?}", r_ok.diagnostics);
        assert!(
            !r_ok.expr_errors.is_empty(),
            "expected TypeCheckOutput.expr_errors to be populated"
        );

        let bad_src = r#"
pub enum MyErr { Fail }
pub fn may_fail() -> u64 ! MyErr { return 1 }
pub fn may_bool() -> bool ! MyErr { return true }
pub fn take_u64(x: u64) {}

pub fn bad_cases(cond: bool) -> u64 {
    let r = may_fail()
    let x: u64 = may_fail()
    let mut y: u64 = 0
    y = may_fail()
    may_fail()
    take_u64(may_fail())
    if may_bool() {}
    while may_bool() {}
    let neg = -may_fail()
    let sum = may_fail() + 1
    let cmp = r == 1
    if cond {
        return may_fail()
    }
    match cond {
        true => return may_fail(),
        false => return 0,
    }
}
"#;
        let p_bad = parse_file("err_bad.faro", bad_src);
        assert!(p_bad.diagnostics.is_empty(), "{:?}", p_bad.diagnostics);
        let r_bad = check_single_file("err_bad.faro", &p_bad.file);
        let unhandled = r_bad
            .diagnostics
            .iter()
            .filter(|d| d.code == "E_UNHANDLED_ERROR")
            .count();
        assert_eq!(unhandled, 11, "{:#?}", r_bad.diagnostics);
    }

    #[test]
    fn workspace_two_pass_cross_file_forward_refs_and_private_fn_scoping() {
        let mod_a = r#"
fn helper() -> u64 { return 1 }
pub fn make_b() -> BType {
    let n: u64 = helper()
    return BType(val: n)
}
"#;
        let mod_b = r#"
pub struct BType { pub val: u64 }
fn helper() -> bool { return true }
pub fn check_b() -> bool {
    return helper()
}
"#;
        let pa = parse_file("a.faro", mod_a);
        let pb = parse_file("b.faro", mod_b);
        assert!(pa.diagnostics.is_empty(), "{:?}", pa.diagnostics);
        assert!(pb.diagnostics.is_empty(), "{:?}", pb.diagnostics);
        let res = check_files(&[
            CheckUnit {
                module_id: "a",
                file: &pa.file,
            },
            CheckUnit {
                module_id: "b",
                file: &pb.file,
            },
        ]);
        assert!(res.diagnostics.is_empty(), "{:#?}", res.diagnostics);
        assert!(res
            .symbols
            .private_fns
            .contains_key(&("a".into(), "helper".into())));
        assert!(res
            .symbols
            .private_fns
            .contains_key(&("b".into(), "helper".into())));
    }

    #[test]
    fn enforces_fn_return_completeness_and_infinite_while_never() {
        let src = r#"
pub fn diverge_loop() -> Never {
    while true {}
}
pub fn bad_diverge_with_break() -> Never {
    while true { break }
}
pub fn bad_missing_ret() -> u64 {
    let x = 1
}
pub fn ok_tail_expr() -> u64 {
    42
}
"#;
        let parsed = parse_file("ret.faro", src);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let res = check_single_file("ret.faro", &parsed.file);
        let mismatches = res
            .diagnostics
            .iter()
            .filter(|d| d.code == "E_TYPE_MISMATCH")
            .count();
        assert_eq!(mismatches, 2, "{:#?}", res.diagnostics);
    }

    #[test]
    fn hardened_match_checks_variants_scrutinee_error_union_and_non_enum() {
        let src = r#"
pub enum Color { Red, Blue }
pub enum ErrA { A1, A2 }
pub enum ErrB { B1 }
pub enum ErrC { C1 }
pub fn may_a() -> u64 ! ErrA { return 1 }
pub fn may_ab() -> u64 ! ErrA | ErrB { return 1 }

pub fn bad_variants(c: Color) -> u64 {
    let a = match c {
        Color.Red => 1,
        Color.Bogus => 2,
    }
    return match may_a() {
        Ok(v) => v,
        Err(ErrA.Bogus) => 0,
    }
}

pub fn bad_scrutinee_patterns(n: u64) -> u64 {
    let a = match n {
        Some(v) => v,
        None => 0,
    }
    let b = match n {
        true => 1,
        false => 0,
    }
    let c = match n {
        Ok(v) => v,
        Err(_) => 0,
    }
    return match n {
        1 => 10,
    }
}

pub fn onfail_union_ok(x: u64) -> u64 ! ErrA | ErrB
contract {
    onfail match err {
        ErrA.A1 => true,
        ErrA.A2 => true,
        ErrB.B1 => true,
    }
} {
    return x
}

pub fn onfail_union_bad(x: u64) -> u64 ! ErrA | ErrB
contract {
    onfail match err {
        ErrA.A1 => true,
        ErrA.Bogus => true,
        ErrC.C1 => true,
    }
} {
    return x
}
"#;
        let parsed = parse_file("hard_match.faro", src);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let res = check_single_file("hard_match.faro", &parsed.file);
        let codes: Vec<&str> = res.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(
            codes.iter().filter(|&&c| c == "E_UNKNOWN_VARIANT").count(),
            3,
            "{:#?}",
            res.diagnostics
        );
        assert_eq!(
            codes.iter().filter(|&&c| c == "E_TYPE_MISMATCH").count(),
            7,
            "{:#?}",
            res.diagnostics
        );
        assert_eq!(
            codes
                .iter()
                .filter(|&&c| c == "E_MATCH_NON_EXHAUSTIVE")
                .count(),
            7,
            "{:#?}",
            res.diagnostics
        );
    }

    #[test]
    fn enforces_shared_immut_and_container_view_on_sigs_let_and_shared_new() {
        let src = r#"
pub fn bad_sig(a: Shared<Atomic<u64>>, b: Vec<str>, w: str) -> Shared<str> uses [Alloc] {
    let s1: Shared<Atomic<u64>> = Shared.new(Atomic.new(0))
    let s2 = Shared.new(Atomic.new(1))
    let s3 = Shared.try_new(w)
    let v1: Vec<str> = Vec.new()
    let st1: Store<str> = Store.new()
    let m1: Map<str, u64> = Map.new()
    let m2: Map<u64, str> = Map.new()
    return s3?
}
"#;
        let parsed = parse_file("wf_checks.faro", src);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let res = check_single_file("wf_checks.faro", &parsed.file);
        let codes: Vec<&str> = res.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_SHARED_NOT_IMMUTABLE"), "{codes:?}");
        assert!(codes.contains(&"E_VIEW_IN_NON_VIEW"), "{codes:?}");
        assert_eq!(
            codes
                .iter()
                .filter(|&&c| c == "E_SHARED_NOT_IMMUTABLE")
                .count(),
            6,
            "{:#?}",
            res.diagnostics
        );
        assert_eq!(
            codes.iter().filter(|&&c| c == "E_VIEW_IN_NON_VIEW").count(),
            5,
            "{:#?}",
            res.diagnostics
        );
    }

    #[test]
    fn rejects_reserved_shadowing_in_let_none_and_closure_params() {
        let src = r#"
pub fn bad_shadow(opt: Option<u64>) -> u64 {
    let None = 1
    let f = |Some| Some + 1
    let g = |None| 0
    return match opt {
        Some(v) => v,
        None => 0,
    }
}
"#;
        let parsed = parse_file("shadow_let_closure.faro", src);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let res = check_single_file("shadow_let_closure.faro", &parsed.file);
        let shadow_count = res
            .diagnostics
            .iter()
            .filter(|d| d.code == "E_RESERVED_NAME_SHADOWED")
            .count();
        assert_eq!(shadow_count, 3, "{:#?}", res.diagnostics);
    }
}

use crate::symbols::{check_reserved_shadow, type_head_name, FnInfo, SymbolTable};
use crate::ty::{PrimTy, RetTy, Ty, TypeProperties};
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
                pattern, ty, value, ..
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
                        self.expect_assignable(&Ty::Prim(PrimTy::Unit), &expected_ret, &stmt.span);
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
                        if sinfo.module_id != self.current_module && sinfo.module_id != "<prelude>"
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
                        if matches!(
                            name.as_str(),
                            "Slice" | "MutSlice" | "Vec" | "StaticSlice"
                        ) =>
                    {
                        args.first().cloned()
                    }
                    _ => None,
                };
                let mut elem_ty = exp_elem.clone().unwrap_or(Ty::Error);
                for (i, e) in elems.iter().enumerate() {
                    let t = self.check_expr(
                        e,
                        if i == 0 {
                            exp_elem.as_ref()
                        } else {
                            Some(&elem_ty)
                        },
                    );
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
                    self.expect_assignable(&t, &Ty::Prim(PrimTy::Bool), &inner.span);
                    Ty::Prim(PrimTy::Bool)
                }
            },
            ExprKind::Binary { op, lhs, rhs } => {
                self.check_binary(*op, lhs, rhs, expected, &expr.span)
            }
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
                let (exp_params, exp_ret) = match expected {
                    Some(Ty::Fn {
                        params: ps, ret, ..
                    }) => (Some(ps.clone()), Some(ret.ty.clone())),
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
            ExprKind::Match { scrutinee, arms } => {
                self.check_match(scrutinee, arms, expected, &expr.span)
            }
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
                    format!(
                        "Unknown MMIO register field `{field}` on `{}`.",
                        base_ty.display()
                    ),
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
                                format!(
                                    "`{name}(...)` is only allowed inside contract/invariant expressions."
                                ),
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
                                self.expect_assignable(
                                    &ret.ty,
                                    &Ty::Prim(PrimTy::Bool),
                                    &args[1].span,
                                );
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
                    format!(
                        "Expected {} argument(s), found {}.",
                        params.len(),
                        args.len()
                    ),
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
                    format!(
                        "`inout` parameter in call to `{}` is not allowed in contracts.",
                        finfo.name
                    ),
                ));
            }
            let exp_ty = pinfo.ty.subst(&subst);
            let has_unresolved_tp = contains_type_param(&exp_ty);
            let got = self.check_expr(
                &arg.value,
                if has_unresolved_tp {
                    None
                } else {
                    Some(&exp_ty)
                },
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
                    let base_ty = self.expr_types.get(&(
                        base.span.file.clone(),
                        base.span.start,
                        base.span.end,
                    ))?;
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
                format!(
                    "`fail` value `{}` is not a declared error enum.",
                    err_ty.display()
                ),
            ));
            return;
        };
        if !self.current_ret.errors.contains(name) {
            self.diagnostics.push(Diagnostic::error(
                "E_UNDECLARED_ERROR",
                span.clone(),
                format!("Error type `{name}` is not in enclosing function's error set."),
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
                PatternKind::Ident(_) => {
                    saw_wildcard = true;
                    self.bind_pattern(&arm.pattern, &scrut_ty);
                }
                PatternKind::Call { path, .. } if path.len() == 1 && path[0] == "Some" => {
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
            (Ty::Array(g, _), Ty::Named { name, args })
                if matches!(name.as_str(), "Slice" | "Vec") =>
            {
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
}

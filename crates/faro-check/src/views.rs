use faro_diag::{Diagnostic, JsonValue, Span};
use faro_syntax::ast::*;
use faro_types::symbols::{type_head_name, FnInfo};
use faro_types::ty::{PrimTy, Ty, ValueForm};
use faro_types::value_form::classify_ty;
use faro_types::TypeCheckOutput;
use std::collections::{BTreeSet, HashMap, HashSet};

pub fn check_views(units: &[(&str, &File)], typed: &TypeCheckOutput) -> Vec<Diagnostic> {
    let mut checker = ViewChecker {
        typed,
        diagnostics: Vec::new(),
        suppress_diags: false,
        next_temp_id: 1_000_000,
        closure_ctx_stack: Vec::new(),
        temp_mut_views: Vec::new(),
        temp_views: Vec::new(),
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
    /// Direct borrow of a non-view `borrow`/`inout` parameter (survives the call)
    ParamDirect(BindingId, String),
    /// Direct borrow of a local variable, `take` param, or temporary (cannot escape)
    LocalDirect(BindingId, String),
    /// Borrow of a non-view field/subplace of a `view` parameter's own storage
    ViewSelfStorage(BindingId, String),
}

impl Origin {
    fn binding_id(&self) -> BindingId {
        match self {
            Origin::ParamContent(id, _)
            | Origin::ParamDirect(id, _)
            | Origin::LocalDirect(id, _)
            | Origin::ViewSelfStorage(id, _) => *id,
        }
    }
}

struct BindingTable {
    next_id: usize,
    span_to_binding: HashMap<(String, usize, usize), BindingId>,
    pat_to_binding: HashMap<(String, usize, usize), BindingId>,
    block_locals: HashMap<(String, usize, usize), Vec<BindingId>>,
    binding_loop_depth: HashMap<BindingId, usize>,
    last_use: HashMap<BindingId, usize>,
    param_bindings: Vec<(BindingId, String, ParamMode, Ty)>,
}

impl BindingTable {
    fn new() -> Self {
        Self {
            next_id: 0,
            span_to_binding: HashMap::new(),
            pat_to_binding: HashMap::new(),
            block_locals: HashMap::new(),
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
        out_locals: Option<&mut Vec<BindingId>>,
    ) {
        match &pat.kind {
            PatternKind::Ident(name) if name != "_" && name != "None" => {
                let id = self.fresh(loop_depth);
                self.pat_to_binding.insert(Self::span_key(&pat.span), id);
                scope.insert(name.clone(), id);
                if let Some(locals) = out_locals {
                    locals.push(id);
                }
            }
            PatternKind::Tuple(elems) => {
                let mut locals = out_locals;
                for p in elems {
                    self.bind_pattern(p, scope, loop_depth, locals.as_deref_mut());
                }
            }
            PatternKind::Call { args, .. } => {
                let mut locals = out_locals;
                for p in args {
                    self.bind_pattern(p, scope, loop_depth, locals.as_deref_mut());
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
        extra_locals: Vec<BindingId>,
    ) {
        let mut block_scope = scope.clone();
        let depth = loop_ends.len();
        let mut locals = extra_locals;
        for stmt in &block.stmts {
            match &stmt.kind {
                StmtKind::Let { pattern, value, .. } => {
                    self.resolve_expr(value, &block_scope, loop_ends);
                    self.bind_pattern(pattern, &mut block_scope, depth, Some(&mut locals));
                }
                StmtKind::Return(Some(e)) | StmtKind::Fail(e) | StmtKind::Expr(e) => {
                    self.resolve_expr(e, &block_scope, loop_ends);
                }
                StmtKind::While { cond, body, .. } => {
                    let mut inner_ends = loop_ends.to_vec();
                    inner_ends.push(stmt.span.end);
                    self.resolve_expr(cond, &block_scope, &inner_ends);
                    self.resolve_block(body, &block_scope, &inner_ends, Vec::new());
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
                    let mut for_locals = Vec::new();
                    self.bind_pattern(
                        pattern,
                        &mut inner_scope,
                        inner_ends.len(),
                        Some(&mut for_locals),
                    );
                    self.resolve_block(body, &inner_scope, &inner_ends, for_locals);
                }
                StmtKind::With { bindings, body } => {
                    for b in bindings {
                        self.resolve_expr(&b.value, &block_scope, loop_ends);
                    }
                    self.resolve_block(body, &block_scope, loop_ends, Vec::new());
                }
                StmtKind::Assign { target, value } => {
                    self.resolve_expr(target, &block_scope, loop_ends);
                    self.resolve_expr(value, &block_scope, loop_ends);
                }
                StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            }
        }
        self.block_locals
            .insert(Self::span_key(&block.span), locals);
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
                self.resolve_block(then_block, scope, loop_ends, Vec::new());
                if let Some(eb) = else_branch {
                    self.resolve_expr(eb, scope, loop_ends);
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.resolve_expr(scrutinee, scope, loop_ends);
                let depth = loop_ends.len();
                for arm in arms {
                    let mut arm_scope = scope.clone();
                    self.bind_pattern(&arm.pattern, &mut arm_scope, depth, None);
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
                self.resolve_block(b, scope, loop_ends, Vec::new());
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
                table
                    .param_bindings
                    .push((id, name.clone(), p.mode, p.ty.clone()));
            }
        }
        table.resolve_block(body, &scope, &[], Vec::new());
        table
    }

    fn binding_for_expr(&self, span: &Span) -> Option<BindingId> {
        self.span_to_binding.get(&Self::span_key(span)).copied()
    }

    fn binding_for_pat(&self, span: &Span) -> Option<BindingId> {
        self.pat_to_binding.get(&Self::span_key(span)).copied()
    }
}

#[derive(Clone, PartialEq, Eq)]
struct FlowState {
    origins: HashMap<BindingId, BTreeSet<Origin>>,
    closure_captures: HashMap<BindingId, BTreeSet<String>>,
    closure_ret_origins: HashMap<BindingId, BTreeSet<Origin>>,
    closure_env_origins: HashMap<BindingId, BTreeSet<Origin>>,
    var_is_view: HashMap<BindingId, bool>,
    var_is_mut_view: HashMap<BindingId, bool>,
    var_borrows_origin: HashMap<BindingId, bool>,
    var_is_shared: HashMap<BindingId, bool>,
    var_names: HashMap<BindingId, String>,
    param_ids: BTreeSet<BindingId>,
    borrow_or_inout_param_ids: BTreeSet<BindingId>,
}

impl FlowState {
    fn new() -> Self {
        Self {
            origins: HashMap::new(),
            closure_captures: HashMap::new(),
            closure_ret_origins: HashMap::new(),
            closure_env_origins: HashMap::new(),
            var_is_view: HashMap::new(),
            var_is_mut_view: HashMap::new(),
            var_borrows_origin: HashMap::new(),
            var_is_shared: HashMap::new(),
            var_names: HashMap::new(),
            param_ids: BTreeSet::new(),
            borrow_or_inout_param_ids: BTreeSet::new(),
        }
    }

    fn join_from(&mut self, other: &FlowState) {
        for (k, v) in &other.origins {
            self.origins
                .entry(*k)
                .or_default()
                .extend(v.iter().cloned());
        }
        for (k, v) in &other.closure_captures {
            self.closure_captures
                .entry(*k)
                .or_default()
                .extend(v.iter().cloned());
        }
        for (k, v) in &other.closure_ret_origins {
            self.closure_ret_origins
                .entry(*k)
                .or_default()
                .extend(v.iter().cloned());
        }
        for (k, v) in &other.closure_env_origins {
            self.closure_env_origins
                .entry(*k)
                .or_default()
                .extend(v.iter().cloned());
        }
        for (k, v) in &other.var_is_view {
            *self.var_is_view.entry(*k).or_insert(false) |= *v;
        }
        for (k, v) in &other.var_is_mut_view {
            *self.var_is_mut_view.entry(*k).or_insert(false) |= *v;
        }
        for (k, v) in &other.var_borrows_origin {
            *self.var_borrows_origin.entry(*k).or_insert(false) |= *v;
        }
        for (k, v) in &other.var_is_shared {
            *self.var_is_shared.entry(*k).or_insert(false) |= *v;
        }
        for (k, v) in &other.var_names {
            self.var_names.entry(*k).or_insert_with(|| v.clone());
        }
        self.param_ids.extend(&other.param_ids);
        self.borrow_or_inout_param_ids
            .extend(&other.borrow_or_inout_param_ids);
    }

    fn join_existing_from(&mut self, other: &FlowState) {
        for (k, ov) in &other.origins {
            if self.var_names.contains_key(k) {
                self.origins
                    .entry(*k)
                    .or_default()
                    .extend(ov.iter().cloned());
            }
        }
        for (k, ov) in &other.closure_captures {
            if self.var_names.contains_key(k) {
                self.closure_captures
                    .entry(*k)
                    .or_default()
                    .extend(ov.iter().cloned());
            }
        }
        for (k, ov) in &other.closure_ret_origins {
            if self.var_names.contains_key(k) {
                self.closure_ret_origins
                    .entry(*k)
                    .or_default()
                    .extend(ov.iter().cloned());
            }
        }
        for (k, ov) in &other.closure_env_origins {
            if self.var_names.contains_key(k) {
                self.closure_env_origins
                    .entry(*k)
                    .or_default()
                    .extend(ov.iter().cloned());
            }
        }
    }
}

#[derive(Default, Clone)]
struct ExprEval {
    origins: BTreeSet<Origin>,
    closure_captures: BTreeSet<String>,
    closure_ret_origins: BTreeSet<Origin>,
    closure_env_origins: BTreeSet<Origin>,
    elem_evals: Option<Vec<ExprEval>>,
}

impl ExprEval {
    fn from_origins(origins: BTreeSet<Origin>) -> Self {
        Self {
            origins,
            ..Self::default()
        }
    }

    fn merge(&mut self, other: ExprEval) {
        self.origins.extend(other.origins);
        self.closure_captures.extend(other.closure_captures);
        self.closure_ret_origins.extend(other.closure_ret_origins);
        self.closure_env_origins.extend(other.closure_env_origins);
        match (&mut self.elem_evals, other.elem_evals) {
            (Some(a), Some(b)) if a.len() == b.len() => {
                for (ea, eb) in a.iter_mut().zip(b) {
                    ea.merge(eb);
                }
            }
            _ => self.elem_evals = None,
        }
    }
}

#[derive(Clone, Copy)]
struct BlockCtx {
    escaping_context: bool,
    tail_view_escapes: bool,
    is_fn_body: bool,
    is_loop_body: bool,
}

struct ClosureCtx {
    closure_locals: BTreeSet<BindingId>,
    closure_params: BTreeSet<BindingId>,
    ret_is_view: bool,
    collected_ret_origins: BTreeSet<Origin>,
}

struct ViewChecker<'a> {
    typed: &'a TypeCheckOutput,
    diagnostics: Vec<Diagnostic>,
    suppress_diags: bool,
    next_temp_id: usize,
    closure_ctx_stack: Vec<ClosureCtx>,
    temp_mut_views: Vec<(BTreeSet<BindingId>, Span)>,
    temp_views: Vec<(BTreeSet<BindingId>, Span)>,
}

impl<'a> ViewChecker<'a> {
    fn emit(&mut self, diag: Diagnostic) {
        if !self.suppress_diags {
            self.diagnostics.push(diag);
        }
    }

    fn fresh_temp_origin(&mut self, label: &str) -> Origin {
        let id = BindingId(self.next_temp_id);
        self.next_temp_id += 1;
        Origin::LocalDirect(id, label.to_string())
    }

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

    fn is_shared_ty(&self, ty: &Ty) -> bool {
        !ty.is_error() && classify_ty(ty, &self.typed.symbols).form == ValueForm::Shared
    }

    fn is_mut_view_ty(ty: &Ty) -> bool {
        matches!(ty, Ty::Named { name, .. } if matches!(name.as_str(), "MutRef" | "MutSlice"))
    }

    fn is_builtin_ptr_view_ty(ty: &Ty) -> bool {
        matches!(
            ty,
            Ty::Named { name, .. }
                if matches!(name.as_str(), "Ref" | "MutRef" | "Slice" | "MutSlice")
        )
    }

    fn contains_mut_view_ty(&self, ty: &Ty) -> bool {
        let mut visiting = HashSet::new();
        self.contains_mut_view_rec(ty, &mut visiting)
    }

    fn contains_mut_view_rec(&self, ty: &Ty, visiting: &mut HashSet<String>) -> bool {
        match ty {
            Ty::Named { name, args } => {
                if matches!(name.as_str(), "MutRef" | "MutSlice") {
                    return true;
                }
                if matches!(
                    name.as_str(),
                    "Ref"
                        | "Slice"
                        | "StaticSlice"
                        | "Vec"
                        | "Map"
                        | "Store"
                        | "StringBuilder"
                        | "Shared"
                        | "Handle"
                        | "Ptr"
                        | "MutPtr"
                        | "Volatile"
                        | "Signal"
                        | "Atomic"
                        | "Mmio"
                        | "View"
                ) {
                    return args.iter().any(|a| self.contains_mut_view_rec(a, visiting));
                }
                if !visiting.insert(name.clone()) {
                    return false;
                }
                let res = if let Some(s) = self.typed.symbols.structs.get(name) {
                    let mut subst_map = HashMap::new();
                    for (tp, arg) in s.type_params.iter().zip(args.iter()) {
                        subst_map.insert(tp.clone(), arg.clone());
                    }
                    s.fields.iter().any(|f| {
                        let fty = f.ty.subst(&subst_map);
                        self.contains_mut_view_rec(&fty, visiting)
                    })
                } else if let Some(e) = self.typed.symbols.enums.get(name) {
                    let mut subst_map = HashMap::new();
                    for (tp, arg) in e.type_params.iter().zip(args.iter()) {
                        subst_map.insert(tp.clone(), arg.clone());
                    }
                    e.variants.values().any(|payload| {
                        payload.iter().any(|pty| {
                            let inst = pty.subst(&subst_map);
                            self.contains_mut_view_rec(&inst, visiting)
                        })
                    })
                } else {
                    args.iter().any(|a| self.contains_mut_view_rec(a, visiting))
                };
                visiting.remove(name);
                res
            }
            Ty::Tuple(elems) => elems
                .iter()
                .any(|e| self.contains_mut_view_rec(e, visiting)),
            Ty::Array(elem, _) => self.contains_mut_view_rec(elem, visiting),
            _ => false,
        }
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

    fn origin_binding_ids(origins: &BTreeSet<Origin>) -> BTreeSet<BindingId> {
        origins.iter().map(Origin::binding_id).collect()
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
                    let trait_name = imp.for_type.as_ref().map(|_| match &imp.target_or_trait {
                        TypeExpr::Named { path, .. } => path.segments.join("."),
                        _ => String::new(),
                    });
                    for m in &imp.methods {
                        if let Some(minfo) = self.typed.symbols.lookup_impl_method(
                            trait_name.as_deref(),
                            &recv_name,
                            &m.func.sig.name,
                        ) {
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

    fn init_param_binding(
        &self,
        id: BindingId,
        name: &str,
        mode: ParamMode,
        ty: &Ty,
        flow: &mut FlowState,
    ) {
        flow.param_ids.insert(id);
        if mode != ParamMode::Take {
            flow.borrow_or_inout_param_ids.insert(id);
        }
        flow.var_names.insert(id, name.to_string());
        let is_v = self.is_view_ty(ty);
        let is_mv = self.contains_mut_view_ty(ty);
        flow.var_is_view.insert(id, is_v);
        flow.var_is_mut_view.insert(id, is_mv);
        flow.var_is_shared.insert(id, self.is_shared_ty(ty));
        let mut set = BTreeSet::new();
        if is_v {
            set.insert(Origin::ParamContent(id, name.to_string()));
        } else if !self.is_trivial_ty(ty) {
            if mode == ParamMode::Take {
                set.insert(Origin::LocalDirect(id, name.to_string()));
            } else {
                set.insert(Origin::ParamDirect(id, name.to_string()));
            }
        }
        flow.origins.insert(id, set);
    }

    fn check_fn(&mut self, module_id: &str, decl: &FnDecl, info: &FnInfo) {
        let bindings = BindingTable::build(info, &decl.body);
        let mut flow = FlowState::new();

        for (id, name, mode, ty) in &bindings.param_bindings {
            self.init_param_binding(*id, name, *mode, ty, &mut flow);
        }

        let tail_eval = self.check_block(
            module_id,
            &decl.body,
            &bindings,
            &mut flow,
            BlockCtx {
                escaping_context: true,
                tail_view_escapes: self.is_view_ty(&info.ret.ty),
                is_fn_body: true,
                is_loop_body: false,
            },
        );
        if self.is_view_ty(&info.ret.ty) {
            let tail_span = decl
                .body
                .stmts
                .last()
                .map_or_else(|| decl.body.span.clone(), |s| s.span.clone());
            self.validate_return_origins(&tail_eval.origins, &tail_span);
        }
    }

    fn validate_return_origins(&mut self, origins: &BTreeSet<Origin>, span: &Span) {
        if let Some(ctx) = self.closure_ctx_stack.last_mut() {
            ctx.collected_ret_origins.extend(origins.iter().cloned());
            if !ctx.ret_is_view {
                return;
            }
            let mut diags = Vec::new();
            for orig in origins {
                match orig {
                    Origin::LocalDirect(id, local_name) if ctx.closure_locals.contains(id) => {
                        diags.push(
                            Diagnostic::error(
                                "E_VIEW_ESCAPES_LOCAL",
                                span.clone(),
                                format!(
                                    "Returned view borrows from local variable `{local_name}`, which does not outlive the closure."
                                ),
                            )
                            .with_context("local", JsonValue::Str(local_name.clone())),
                        );
                    }
                    Origin::ViewSelfStorage(id, param_name) if ctx.closure_params.contains(id) => {
                        diags.push(Diagnostic::error(
                            "E_VIEW_SELF_REF",
                            span.clone(),
                            format!(
                                "Cannot return reference to view parameter `{param_name}`'s own storage."
                            ),
                        ));
                    }
                    _ => {}
                }
            }
            for d in diags {
                self.emit(d);
            }
            return;
        }

        for orig in origins {
            match orig {
                Origin::LocalDirect(_, local_name) => {
                    self.emit(
                        Diagnostic::error(
                            "E_VIEW_ESCAPES_LOCAL",
                            span.clone(),
                            format!(
                                "Returned view borrows from local variable `{local_name}`, which does not outlive the function."
                            ),
                        )
                        .with_context("local", JsonValue::Str(local_name.clone())),
                    );
                }
                Origin::ViewSelfStorage(_, param_name) => {
                    self.emit(Diagnostic::error(
                        "E_VIEW_SELF_REF",
                        span.clone(),
                        format!(
                            "Cannot return reference to view parameter `{param_name}`'s own storage."
                        ),
                    ));
                }
                Origin::ParamContent(_, _) | Origin::ParamDirect(_, _) => {}
            }
        }
    }

    fn root_binding(&self, expr: &Expr, bindings: &BindingTable) -> Option<(BindingId, String)> {
        match &expr.kind {
            ExprKind::Ident(n) => bindings
                .binding_for_expr(&expr.span)
                .map(|id| (id, n.clone())),
            ExprKind::SelfRef => bindings
                .binding_for_expr(&expr.span)
                .map(|id| (id, "self".to_string())),
            ExprKind::Field { base, .. } | ExprKind::Index { base, .. } => {
                self.root_binding(base, bindings)
            }
            ExprKind::Tuple(elems) if elems.len() == 1 => self.root_binding(&elems[0], bindings),
            _ => None,
        }
    }

    fn check_mutation_against_live_views(
        &mut self,
        target_id: BindingId,
        target_name: &str,
        mut_span: &Span,
        bindings: &BindingTable,
        flow: &FlowState,
    ) {
        let target_is_mut_view = flow
            .var_is_mut_view
            .get(&target_id)
            .copied()
            .unwrap_or(false);
        let mut target_roots = BTreeSet::new();
        target_roots.insert(target_id);
        if target_is_mut_view {
            if let Some(origs) = flow.origins.get(&target_id) {
                for o in origs {
                    target_roots.insert(o.binding_id());
                }
            }
        }

        let mut diags = Vec::new();
        for (view_id, view_origins) in &flow.origins {
            if *view_id == target_id {
                continue;
            }
            let is_view_or_borrow = flow.var_is_view.get(view_id).copied().unwrap_or(false)
                || flow
                    .var_borrows_origin
                    .get(view_id)
                    .copied()
                    .unwrap_or(false);
            if !is_view_or_borrow {
                continue;
            }
            let used_after = bindings.last_use.get(view_id).copied().unwrap_or(0) > mut_span.end;
            if !used_after {
                continue;
            }
            let borrows_target = view_origins.iter().any(|o| match o {
                Origin::LocalDirect(id, _)
                | Origin::ParamDirect(id, _)
                | Origin::ViewSelfStorage(id, _) => target_roots.contains(id),
                Origin::ParamContent(id, _) => target_is_mut_view && target_roots.contains(id),
            });
            if borrows_target {
                let view_name = flow
                    .var_names
                    .get(view_id)
                    .cloned()
                    .unwrap_or_else(|| "<view>".into());
                diags.push(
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

        for (closure_id, env_origins) in &flow.closure_env_origins {
            if *closure_id == target_id {
                continue;
            }
            let used_after = bindings.last_use.get(closure_id).copied().unwrap_or(0) > mut_span.end;
            if !used_after {
                continue;
            }
            let borrows_target = env_origins.iter().any(|o| match o {
                Origin::LocalDirect(id, _)
                | Origin::ParamDirect(id, _)
                | Origin::ViewSelfStorage(id, _) => target_roots.contains(id),
                Origin::ParamContent(id, _) => target_is_mut_view && target_roots.contains(id),
            });
            if borrows_target {
                let closure_name = flow
                    .var_names
                    .get(closure_id)
                    .cloned()
                    .unwrap_or_else(|| "<closure>".into());
                diags.push(
                    Diagnostic::error(
                        "E_BORROWED_BY_VIEW",
                        mut_span.clone(),
                        format!(
                            "Cannot mutate `{target_name}` while live closure `{closure_name}` still borrows from it."
                        ),
                    )
                    .with_context("target", JsonValue::Str(target_name.to_string()))
                    .with_context("view", JsonValue::Str(closure_name)),
                );
            }
        }

        for (temp_roots, _) in &self.temp_mut_views {
            if temp_roots.iter().any(|id| target_roots.contains(id)) {
                diags.push(
                    Diagnostic::error(
                        "E_BORROWED_BY_VIEW",
                        mut_span.clone(),
                        format!(
                            "Cannot mutate `{target_name}` while temporary mutable view borrows from it."
                        ),
                    )
                    .with_context("target", JsonValue::Str(target_name.to_string())),
                );
                break;
            }
        }

        for (temp_roots, _) in &self.temp_views {
            if temp_roots.iter().any(|id| target_roots.contains(id)) {
                diags.push(
                    Diagnostic::error(
                        "E_BORROWED_BY_VIEW",
                        mut_span.clone(),
                        format!(
                            "Cannot mutate `{target_name}` while temporary view borrows from it."
                        ),
                    )
                    .with_context("target", JsonValue::Str(target_name.to_string())),
                );
                break;
            }
        }

        for d in diags {
            self.emit(d);
        }
    }

    fn check_read_against_live_mut_views(
        &mut self,
        target_id: BindingId,
        target_name: &str,
        access_span: &Span,
        bindings: &BindingTable,
        flow: &FlowState,
    ) {
        let mut diags = Vec::new();
        for (view_id, view_origins) in &flow.origins {
            if *view_id == target_id {
                continue;
            }
            if !flow.var_is_mut_view.get(view_id).copied().unwrap_or(false) {
                continue;
            }
            let used_after = bindings.last_use.get(view_id).copied().unwrap_or(0) > access_span.end;
            if !used_after {
                continue;
            }
            let borrows_target = view_origins.iter().any(|o| o.binding_id() == target_id);
            if borrows_target {
                let view_name = flow
                    .var_names
                    .get(view_id)
                    .cloned()
                    .unwrap_or_else(|| "<mut_view>".into());
                diags.push(
                    Diagnostic::error(
                        "E_BORROWED_BY_VIEW",
                        access_span.clone(),
                        format!(
                            "Cannot borrow `{target_name}` while live mutable view `{view_name}` exclusively borrows from it."
                        ),
                    )
                    .with_context("target", JsonValue::Str(target_name.to_string()))
                    .with_context("view", JsonValue::Str(view_name)),
                );
            }
        }

        for (temp_roots, _) in &self.temp_mut_views {
            if temp_roots.contains(&target_id) {
                diags.push(
                    Diagnostic::error(
                        "E_BORROWED_BY_VIEW",
                        access_span.clone(),
                        format!(
                            "Cannot borrow `{target_name}` while temporary mutable view exclusively borrows from it."
                        ),
                    )
                    .with_context("target", JsonValue::Str(target_name.to_string())),
                );
                break;
            }
        }

        for d in diags {
            self.emit(d);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn bind_pattern(
        &self,
        pat: &Pattern,
        ty: &Ty,
        val_eval: &ExprEval,
        val_expr: Option<&Expr>,
        bindings: &BindingTable,
        flow: &mut FlowState,
        inherit_origins_for_non_view: bool,
    ) {
        match &pat.kind {
            PatternKind::Ident(name) if name != "_" && name != "None" => {
                if let Some(id) = bindings.binding_for_pat(&pat.span) {
                    flow.var_names.insert(id, name.clone());
                    let effective_ty = if ty.is_error() {
                        val_expr.and_then(|e| self.expr_ty(&e.span)).unwrap_or(ty)
                    } else {
                        ty
                    };
                    let is_v = self.is_view_ty(effective_ty);
                    let is_mv = self.contains_mut_view_ty(effective_ty);
                    let is_shared = self.is_shared_ty(effective_ty);
                    flow.var_is_view.insert(id, is_v);
                    flow.var_is_mut_view.insert(id, is_mv);
                    flow.var_is_shared.insert(id, is_shared);

                    if is_v {
                        flow.origins.insert(id, val_eval.origins.clone());
                    } else if inherit_origins_for_non_view
                        && !self.is_trivial_ty(effective_ty)
                        && !val_eval.origins.is_empty()
                    {
                        flow.origins.insert(id, val_eval.origins.clone());
                        flow.var_borrows_origin.insert(id, true);
                    } else if !self.is_trivial_ty(effective_ty) {
                        let mut own = BTreeSet::new();
                        own.insert(Origin::LocalDirect(id, name.clone()));
                        flow.origins.insert(id, own);
                    } else {
                        flow.origins.insert(id, BTreeSet::new());
                    }

                    if !val_eval.closure_captures.is_empty() {
                        flow.closure_captures
                            .insert(id, val_eval.closure_captures.clone());
                    } else {
                        flow.closure_captures.remove(&id);
                    }
                    if !val_eval.closure_ret_origins.is_empty() {
                        flow.closure_ret_origins
                            .insert(id, val_eval.closure_ret_origins.clone());
                    } else {
                        flow.closure_ret_origins.remove(&id);
                    }
                    if !val_eval.closure_env_origins.is_empty() {
                        flow.closure_env_origins
                            .insert(id, val_eval.closure_env_origins.clone());
                    } else {
                        flow.closure_env_origins.remove(&id);
                    }
                }
            }
            PatternKind::Tuple(elems) => {
                if elems.len() == 1 {
                    self.bind_pattern(
                        &elems[0],
                        ty,
                        val_eval,
                        val_expr,
                        bindings,
                        flow,
                        inherit_origins_for_non_view,
                    );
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
                    let sub_eval = val_eval
                        .elem_evals
                        .as_ref()
                        .and_then(|ev| ev.get(i))
                        .unwrap_or(val_eval);
                    self.bind_pattern(
                        p,
                        sub_ty,
                        sub_eval,
                        sub_expr,
                        bindings,
                        flow,
                        inherit_origins_for_non_view,
                    );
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
                        self.bind_pattern(
                            p,
                            &inner,
                            val_eval,
                            None,
                            bindings,
                            flow,
                            inherit_origins_for_non_view,
                        );
                    }
                } else if path.len() == 1 && (path[0] == "Ok" || path[0] == "Err") {
                    if let Some(p) = args.first() {
                        let inner_ty = if path[0] == "Ok" { ty } else { &Ty::Error };
                        self.bind_pattern(
                            p,
                            inner_ty,
                            val_eval,
                            None,
                            bindings,
                            flow,
                            inherit_origins_for_non_view,
                        );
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
                                self.bind_pattern(
                                    p,
                                    &inst_pt,
                                    val_eval,
                                    None,
                                    bindings,
                                    flow,
                                    inherit_origins_for_non_view,
                                );
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn check_block(
        &mut self,
        module_id: &str,
        block: &Block,
        bindings: &BindingTable,
        flow: &mut FlowState,
        ctx: BlockCtx,
    ) -> ExprEval {
        let mut tail_eval = ExprEval::default();
        let len = block.stmts.len();
        for (idx, stmt) in block.stmts.iter().enumerate() {
            let is_last = idx + 1 == len;
            let stmt_ctx = BlockCtx {
                escaping_context: ctx.escaping_context && is_last,
                tail_view_escapes: ctx.tail_view_escapes && is_last,
                is_fn_body: false,
                is_loop_body: false,
            };
            let ev = self.check_stmt(module_id, stmt, bindings, flow, stmt_ctx);
            if is_last {
                tail_eval = ev;
            }
        }

        if !ctx.is_fn_body {
            if let Some(local_ids) = bindings
                .block_locals
                .get(&BindingTable::span_key(&block.span))
            {
                if !local_ids.is_empty() {
                    let local_set: BTreeSet<BindingId> = local_ids.iter().copied().collect();
                    let mut diags = Vec::new();
                    for map in [
                        &flow.origins,
                        &flow.closure_ret_origins,
                        &flow.closure_env_origins,
                    ] {
                        for (outer_id, origs) in map {
                            if local_set.contains(outer_id) {
                                continue;
                            }
                            let last_use = bindings.last_use.get(outer_id).copied().unwrap_or(0);
                            let escapes_block = if ctx.is_loop_body {
                                last_use >= block.span.end
                            } else {
                                last_use > block.span.end
                            };
                            if !escapes_block {
                                continue;
                            }
                            for orig in origs {
                                if let Origin::LocalDirect(lid, lname) = orig {
                                    if local_set.contains(lid) {
                                        diags.push(
                                            Diagnostic::error(
                                                "E_VIEW_ESCAPES_LOCAL",
                                                block.span.clone(),
                                                format!(
                                                    "View borrows from block-local variable `{lname}`, which does not outlive the enclosing scope."
                                                ),
                                            )
                                            .with_context("local", JsonValue::Str(lname.clone())),
                                        );
                                    }
                                }
                            }
                        }
                    }
                    for d in diags {
                        self.emit(d);
                    }
                }
            }
        }

        tail_eval
    }

    fn check_block_expr_tail_escape(
        &mut self,
        block: &Block,
        tail_eval: &mut ExprEval,
        expr_span: &Span,
        tail_view_escapes: bool,
        bindings: &BindingTable,
    ) {
        let Some(local_ids) = bindings
            .block_locals
            .get(&BindingTable::span_key(&block.span))
        else {
            return;
        };
        if local_ids.is_empty() {
            return;
        }
        let local_set: BTreeSet<BindingId> = local_ids.iter().copied().collect();

        // Check closure return & env origins unconditionally against block-local bindings
        let mut reported_closure_locals: BTreeSet<BindingId> = BTreeSet::new();
        for origs in [
            &tail_eval.closure_ret_origins,
            &tail_eval.closure_env_origins,
        ] {
            for orig in origs {
                if let Origin::LocalDirect(lid, lname) = orig {
                    if local_set.contains(lid) && reported_closure_locals.insert(*lid) {
                        self.emit(
                            Diagnostic::error(
                                "E_VIEW_ESCAPES_LOCAL",
                                expr_span.clone(),
                                format!(
                                    "Closure borrows from block-local variable `{lname}`, which does not outlive the block."
                                ),
                            )
                            .with_context("local", JsonValue::Str(lname.clone())),
                        );
                    }
                }
            }
        }
        tail_eval
            .closure_ret_origins
            .retain(|o| !matches!(o, Origin::LocalDirect(lid, _) if local_set.contains(lid)));
        tail_eval
            .closure_env_origins
            .retain(|o| !matches!(o, Origin::LocalDirect(lid, _) if local_set.contains(lid)));

        let is_view = self.expr_ty(expr_span).is_some_and(|t| self.is_view_ty(t));
        if !(is_view || tail_view_escapes) {
            return;
        }

        let mut remaining = BTreeSet::new();
        for orig in &tail_eval.origins {
            if let Origin::LocalDirect(lid, lname) = orig {
                if local_set.contains(lid) {
                    self.emit(
                        Diagnostic::error(
                            "E_VIEW_ESCAPES_LOCAL",
                            expr_span.clone(),
                            format!(
                                "View borrows from block-local variable `{lname}`, which does not outlive the block."
                            ),
                        )
                        .with_context("local", JsonValue::Str(lname.clone())),
                    );
                    continue;
                }
            }
            remaining.insert(orig.clone());
        }
        tail_eval.origins = remaining;
    }

    fn validate_assign_to_param_view(
        &mut self,
        root_id: BindingId,
        root_name: &str,
        val_origins: &BTreeSet<Origin>,
        span: &Span,
    ) {
        for orig in val_origins {
            match orig {
                Origin::LocalDirect(_, local_name) => {
                    self.emit(
                        Diagnostic::error(
                            "E_VIEW_ESCAPES_LOCAL",
                            span.clone(),
                            format!(
                                "Cannot store view borrowing local `{local_name}` into parameter `{root_name}`."
                            ),
                        )
                        .with_context("local", JsonValue::Str(local_name.clone())),
                    );
                }
                Origin::ViewSelfStorage(_, param_name) => {
                    self.emit(Diagnostic::error(
                        "E_VIEW_SELF_REF",
                        span.clone(),
                        format!(
                            "Cannot store reference to view parameter `{param_name}`'s own storage into parameter `{root_name}`."
                        ),
                    ));
                }
                Origin::ParamContent(p, _) | Origin::ParamDirect(p, _) if *p != root_id => {
                    self.emit(Diagnostic::error(
                        "E_VIEW_ESCAPE_ASSIGN",
                        span.clone(),
                        format!(
                            "Cannot store a view into parameter `{root_name}` unless derived from `{root_name}` or `static`."
                        ),
                    ));
                }
                Origin::ParamContent(_, _) | Origin::ParamDirect(_, _) => {}
            }
        }
    }

    fn check_stmt(
        &mut self,
        module_id: &str,
        stmt: &Stmt,
        bindings: &BindingTable,
        flow: &mut FlowState,
        ctx: BlockCtx,
    ) -> ExprEval {
        match &stmt.kind {
            StmtKind::Let { pattern, value, .. } => {
                let val_eval = self.eval_expr(module_id, value, bindings, flow, false, false);
                let val_ty = self.expr_ty(&value.span).cloned().unwrap_or(Ty::Error);
                self.bind_pattern(
                    pattern,
                    &val_ty,
                    &val_eval,
                    Some(value),
                    bindings,
                    flow,
                    false,
                );
                ExprEval::default()
            }
            StmtKind::Return(Some(e)) => {
                let ret_eval = self.eval_expr(module_id, e, bindings, flow, true, false);
                let ret_is_view = self.expr_ty(&e.span).is_some_and(|t| self.is_view_ty(t));
                if ret_is_view {
                    self.validate_return_origins(&ret_eval.origins, &e.span);
                }
                ExprEval::default()
            }
            StmtKind::Fail(e) => {
                self.eval_expr(module_id, e, bindings, flow, true, false);
                ExprEval::default()
            }
            StmtKind::Assign { target, value } => {
                let unwrapped_target = Self::unwrap_parens(target);
                let is_whole_var = matches!(
                    unwrapped_target.kind,
                    ExprKind::Ident(_) | ExprKind::SelfRef
                );
                let val_eval =
                    self.eval_expr(module_id, value, bindings, flow, !is_whole_var, false);

                if let Some((root_id, root_name)) = self.root_binding(target, bindings) {
                    self.check_mutation_against_live_views(
                        root_id,
                        &root_name,
                        &target.span,
                        bindings,
                        flow,
                    );

                    if is_whole_var {
                        if flow.var_is_view.get(&root_id).copied().unwrap_or(false) {
                            if flow.param_ids.contains(&root_id) {
                                self.validate_assign_to_param_view(
                                    root_id,
                                    &root_name,
                                    &val_eval.origins,
                                    &stmt.span,
                                );
                            }
                            flow.origins.insert(root_id, val_eval.origins.clone());
                        }
                        if !val_eval.closure_captures.is_empty() {
                            flow.closure_captures
                                .insert(root_id, val_eval.closure_captures.clone());
                        } else {
                            flow.closure_captures.remove(&root_id);
                        }
                        if !val_eval.closure_ret_origins.is_empty() {
                            flow.closure_ret_origins
                                .insert(root_id, val_eval.closure_ret_origins.clone());
                        } else {
                            flow.closure_ret_origins.remove(&root_id);
                        }
                        if !val_eval.closure_env_origins.is_empty() {
                            flow.closure_env_origins
                                .insert(root_id, val_eval.closure_env_origins.clone());
                        } else {
                            flow.closure_env_origins.remove(&root_id);
                        }
                    } else if flow.param_ids.contains(&root_id)
                        && self
                            .expr_ty(&value.span)
                            .is_some_and(|t| self.is_view_ty(t))
                    {
                        let derived_from_same = val_eval.origins.iter().all(|o| match o {
                            Origin::ParamContent(p, _) | Origin::ParamDirect(p, _) => *p == root_id,
                            Origin::LocalDirect(_, _) | Origin::ViewSelfStorage(_, _) => false,
                        });
                        if !val_eval.origins.is_empty() && !derived_from_same {
                            self.emit(Diagnostic::error(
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
                        && flow.var_is_view.get(&root_id).copied().unwrap_or(false)
                    {
                        flow.origins
                            .entry(root_id)
                            .or_default()
                            .extend(val_eval.origins);
                    }
                }
                ExprEval::default()
            }
            StmtKind::While { cond, body, .. } => {
                let pre_loop = flow.clone();
                let mut loop_entry = pre_loop.clone();
                let prev_suppress = self.suppress_diags;
                self.suppress_diags = true;
                let loop_ctx = BlockCtx {
                    escaping_context: false,
                    tail_view_escapes: false,
                    is_fn_body: false,
                    is_loop_body: true,
                };

                for _ in 0..16 {
                    let mut iter_flow = loop_entry.clone();
                    self.eval_expr(module_id, cond, bindings, &mut iter_flow, false, false);
                    self.check_block(module_id, body, bindings, &mut iter_flow, loop_ctx);
                    let mut next_entry = pre_loop.clone();
                    next_entry.join_existing_from(&iter_flow);
                    if next_entry == loop_entry {
                        break;
                    }
                    loop_entry = next_entry;
                }

                self.suppress_diags = prev_suppress;
                let mut final_flow = loop_entry;
                self.eval_expr(module_id, cond, bindings, &mut final_flow, false, false);
                self.check_block(module_id, body, bindings, &mut final_flow, loop_ctx);
                let mut after = pre_loop;
                after.join_existing_from(&final_flow);
                *flow = after;
                ExprEval::default()
            }
            StmtKind::For {
                is_inout,
                pattern,
                iter,
                body,
            } => {
                let iter_eval = self.eval_expr(module_id, iter, bindings, flow, false, false);
                if *is_inout {
                    if let Some((root_id, root_name)) = self.root_binding(iter, bindings) {
                        self.check_mutation_against_live_views(
                            root_id, &root_name, &iter.span, bindings, flow,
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
                let inherit = !*is_inout && !self.is_trivial_ty(&elem_ty);

                let pre_loop = flow.clone();
                let mut loop_entry = pre_loop.clone();
                let prev_suppress = self.suppress_diags;
                self.suppress_diags = true;
                let loop_ctx = BlockCtx {
                    escaping_context: false,
                    tail_view_escapes: false,
                    is_fn_body: false,
                    is_loop_body: true,
                };

                for _ in 0..16 {
                    let mut iter_flow = loop_entry.clone();
                    self.bind_pattern(
                        pattern,
                        &elem_ty,
                        &iter_eval,
                        None,
                        bindings,
                        &mut iter_flow,
                        inherit,
                    );
                    self.check_block(module_id, body, bindings, &mut iter_flow, loop_ctx);
                    let mut next_entry = pre_loop.clone();
                    next_entry.join_existing_from(&iter_flow);
                    if next_entry == loop_entry {
                        break;
                    }
                    loop_entry = next_entry;
                }

                self.suppress_diags = prev_suppress;
                let mut final_flow = loop_entry;
                self.bind_pattern(
                    pattern,
                    &elem_ty,
                    &iter_eval,
                    None,
                    bindings,
                    &mut final_flow,
                    inherit,
                );
                self.check_block(module_id, body, bindings, &mut final_flow, loop_ctx);
                let mut after = pre_loop;
                after.join_existing_from(&final_flow);
                *flow = after;
                ExprEval::default()
            }
            StmtKind::With { bindings: ws, body } => {
                for b in ws {
                    self.eval_expr(module_id, &b.value, bindings, flow, false, b.is_inout);
                    if b.is_inout {
                        if let Some((root_id, root_name)) = self.root_binding(&b.value, bindings) {
                            self.check_mutation_against_live_views(
                                root_id,
                                &root_name,
                                &b.value.span,
                                bindings,
                                flow,
                            );
                        }
                    }
                }
                let mut ev = self.check_block(
                    module_id,
                    body,
                    bindings,
                    flow,
                    BlockCtx {
                        escaping_context: ctx.escaping_context,
                        tail_view_escapes: ctx.tail_view_escapes,
                        is_fn_body: false,
                        is_loop_body: false,
                    },
                );
                self.check_block_expr_tail_escape(
                    body,
                    &mut ev,
                    &stmt.span,
                    ctx.tail_view_escapes,
                    bindings,
                );
                ev
            }
            StmtKind::Expr(e) => {
                self.eval_expr(module_id, e, bindings, flow, ctx.escaping_context, false)
            }
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => ExprEval::default(),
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

    fn emit_closure_captures(&mut self, captures: &BTreeSet<String>, span: &Span) {
        for fv in captures {
            self.emit(Diagnostic::error(
                "E_ESCAPING_CLOSURE_BORROW",
                span.clone(),
                format!(
                    "Escaping closure cannot capture or mutate `{fv}` (only `trivial`, `shared`, or moved `owned` values may be captured)."
                ),
            ));
        }
    }

    fn eval_expr(
        &mut self,
        module_id: &str,
        expr: &Expr,
        bindings: &BindingTable,
        flow: &mut FlowState,
        escaping_context: bool,
        in_mut_place: bool,
    ) -> ExprEval {
        let ev = self.eval_expr_inner(
            module_id,
            expr,
            bindings,
            flow,
            escaping_context,
            in_mut_place,
        );
        // `static str` values never borrow from locals, but their subexpressions
        // (e.g. a block `{ v.push(1); "ok" }`) must still be checked.
        if matches!(
            self.expr_ty(&expr.span),
            Some(Ty::Prim(PrimTy::StaticStr)) | Some(Ty::StrLit)
        ) {
            return ExprEval::default();
        }
        ev
    }

    fn eval_expr_inner(
        &mut self,
        module_id: &str,
        expr: &Expr,
        bindings: &BindingTable,
        flow: &mut FlowState,
        escaping_context: bool,
        in_mut_place: bool,
    ) -> ExprEval {
        match &expr.kind {
            ExprKind::Ident(name) => {
                let Some(id) = bindings.binding_for_expr(&expr.span) else {
                    return ExprEval::default();
                };
                if !in_mut_place
                    && !self
                        .expr_ty(&expr.span)
                        .is_some_and(|t| self.is_trivial_ty(t))
                {
                    self.check_read_against_live_mut_views(id, name, &expr.span, bindings, flow);
                }
                let captures = flow.closure_captures.get(&id).cloned().unwrap_or_default();
                if escaping_context && !captures.is_empty() {
                    self.emit_closure_captures(&captures, &expr.span);
                }
                let ret_origins = flow
                    .closure_ret_origins
                    .get(&id)
                    .cloned()
                    .unwrap_or_default();
                let env_origins = flow
                    .closure_env_origins
                    .get(&id)
                    .cloned()
                    .unwrap_or_default();
                let origins = if self
                    .expr_ty(&expr.span)
                    .is_some_and(|t| self.is_trivial_ty(t))
                {
                    BTreeSet::new()
                } else {
                    flow.origins.get(&id).cloned().unwrap_or_default()
                };
                ExprEval {
                    origins,
                    closure_captures: captures,
                    closure_ret_origins: ret_origins,
                    closure_env_origins: env_origins,
                    elem_evals: None,
                }
            }
            ExprKind::SelfRef => {
                let Some(id) = bindings.binding_for_expr(&expr.span) else {
                    return ExprEval::default();
                };
                if !in_mut_place
                    && !self
                        .expr_ty(&expr.span)
                        .is_some_and(|t| self.is_trivial_ty(t))
                {
                    self.check_read_against_live_mut_views(id, "self", &expr.span, bindings, flow);
                }
                let origins = if self
                    .expr_ty(&expr.span)
                    .is_some_and(|t| self.is_trivial_ty(t))
                {
                    BTreeSet::new()
                } else {
                    flow.origins.get(&id).cloned().unwrap_or_default()
                };
                ExprEval::from_origins(origins)
            }
            ExprKind::Field { base, .. } => {
                let base_eval =
                    self.eval_expr(module_id, base, bindings, flow, false, in_mut_place);
                let base_ty = self.expr_ty(&base.span);
                let field_is_view = self.expr_ty(&expr.span).is_some_and(|t| self.is_view_ty(t));
                let base_is_user_view_struct =
                    base_ty.is_some_and(|t| self.is_view_ty(t) && !Self::is_builtin_ptr_view_ty(t));

                if base_is_user_view_struct && !field_is_view {
                    if let Some((root_id, root_name)) = self.root_binding(base, bindings) {
                        let root_is_builtin_ptr_view = match self.root_expr_ty(base) {
                            Some(rt) => Self::is_builtin_ptr_view_ty(rt),
                            None => false,
                        };
                        if root_is_builtin_ptr_view {
                            return base_eval;
                        }
                        let mut own = BTreeSet::new();
                        if flow.param_ids.contains(&root_id) {
                            own.insert(Origin::ViewSelfStorage(root_id, root_name));
                        } else {
                            own.insert(Origin::LocalDirect(root_id, root_name));
                        }
                        return ExprEval::from_origins(own);
                    }
                    // Accessing a non-view field of a temporary `view struct`
                    let mut own = BTreeSet::new();
                    own.insert(self.fresh_temp_origin("<temporary>"));
                    return ExprEval::from_origins(own);
                }

                if self
                    .expr_ty(&expr.span)
                    .is_some_and(|t| self.is_trivial_ty(t))
                {
                    return ExprEval::default();
                }
                base_eval
            }
            ExprKind::Call { callee, args } => self.eval_call(
                module_id,
                expr,
                callee,
                args,
                bindings,
                flow,
                escaping_context,
            ),
            ExprKind::Closure { params, body } => self.eval_closure(
                module_id,
                expr,
                params,
                body,
                bindings,
                flow,
                escaping_context,
            ),
            ExprKind::Tuple(es) => {
                if es.len() == 1 {
                    return self.eval_expr(
                        module_id,
                        &es[0],
                        bindings,
                        flow,
                        escaping_context,
                        in_mut_place,
                    );
                }
                let prev_mut_len = self.temp_mut_views.len();
                let prev_views_len = self.temp_views.len();
                let mut combined = ExprEval::default();
                let mut elem_evals = Vec::with_capacity(es.len());
                for e in es {
                    let ev = self.eval_expr(module_id, e, bindings, flow, escaping_context, false);
                    self.record_temp_sibling_views(e, &ev.origins);
                    combined.merge(ev.clone());
                    elem_evals.push(ev);
                }
                self.temp_mut_views.truncate(prev_mut_len);
                self.temp_views.truncate(prev_views_len);
                combined.elem_evals = Some(elem_evals);
                combined
            }
            ExprKind::Array(es) => {
                let prev_mut_len = self.temp_mut_views.len();
                let prev_views_len = self.temp_views.len();
                let mut combined = ExprEval::default();
                for e in es {
                    // Arrays cannot hold escaping-borrow closures
                    let ev = self.eval_expr(module_id, e, bindings, flow, true, false);
                    self.record_temp_sibling_views(e, &ev.origins);
                    combined.merge(ev);
                }
                self.temp_mut_views.truncate(prev_mut_len);
                self.temp_views.truncate(prev_views_len);
                if self.expr_ty(&expr.span).is_some_and(|t| self.is_view_ty(t)) {
                    combined.origins.insert(self.fresh_temp_origin("<array>"));
                }
                combined
            }
            ExprKind::ArrayRepeat { elem, count } => {
                self.eval_expr(module_id, count, bindings, flow, false, false);
                let mut ev = self.eval_expr(module_id, elem, bindings, flow, true, false);
                if self.expr_ty(&expr.span).is_some_and(|t| self.is_view_ty(t)) {
                    ev.origins.insert(self.fresh_temp_origin("<array>"));
                }
                ev
            }
            ExprKind::Unary { expr: e, .. } | ExprKind::Await(e) | ExprKind::Try(e) => {
                self.eval_expr(module_id, e, bindings, flow, escaping_context, in_mut_place)
            }
            ExprKind::Index { base, index } => {
                self.eval_expr(module_id, index, bindings, flow, false, false);
                self.eval_expr(module_id, base, bindings, flow, false, in_mut_place)
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                self.eval_expr(module_id, lhs, bindings, flow, false, false);
                self.eval_expr(module_id, rhs, bindings, flow, false, false);
                ExprEval::default()
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                self.eval_expr(module_id, cond, bindings, flow, false, false);
                let tail_view_escapes = escaping_context
                    || self.expr_ty(&expr.span).is_some_and(|t| self.is_view_ty(t));
                let pre_if = flow.clone();
                let mut then_ev = self.check_block(
                    module_id,
                    then_block,
                    bindings,
                    flow,
                    BlockCtx {
                        escaping_context,
                        tail_view_escapes,
                        is_fn_body: false,
                        is_loop_body: false,
                    },
                );
                self.check_block_expr_tail_escape(
                    then_block,
                    &mut then_ev,
                    &expr.span,
                    tail_view_escapes,
                    bindings,
                );
                if let Some(eb) = else_branch {
                    let mut else_flow = pre_if;
                    let else_ev = self.eval_expr(
                        module_id,
                        eb,
                        bindings,
                        &mut else_flow,
                        escaping_context,
                        false,
                    );
                    flow.join_from(&else_flow);
                    then_ev.merge(else_ev);
                } else {
                    flow.join_from(&pre_if);
                }
                then_ev
            }
            ExprKind::Match { scrutinee, arms } => {
                let scrut_eval = self.eval_expr(module_id, scrutinee, bindings, flow, false, false);
                let scrut_ty = self.expr_ty(&scrutinee.span).cloned().unwrap_or(Ty::Error);
                if arms.is_empty() {
                    return ExprEval::default();
                }
                let pre_match = flow.clone();
                let mut joined_flow: Option<FlowState> = None;
                let mut combined: Option<ExprEval> = None;
                for arm in arms {
                    let mut arm_flow = pre_match.clone();
                    self.bind_pattern(
                        &arm.pattern,
                        &scrut_ty,
                        &scrut_eval,
                        None,
                        bindings,
                        &mut arm_flow,
                        !self.is_trivial_ty(&scrut_ty),
                    );
                    let diverges = matches!(
                        &arm.body,
                        ArmBody::Fail(_) | ArmBody::Return(_) | ArmBody::Break | ArmBody::Continue
                    );
                    match &arm.body {
                        ArmBody::Expr(e) => {
                            let ev = self.eval_expr(
                                module_id,
                                e,
                                bindings,
                                &mut arm_flow,
                                escaping_context,
                                false,
                            );
                            match &mut combined {
                                None => combined = Some(ev),
                                Some(c) => c.merge(ev),
                            }
                        }
                        ArmBody::Fail(e) => {
                            self.eval_expr(module_id, e, bindings, &mut arm_flow, true, false);
                        }
                        ArmBody::Return(Some(e)) => {
                            let ret_ev =
                                self.eval_expr(module_id, e, bindings, &mut arm_flow, true, false);
                            if self.expr_ty(&e.span).is_some_and(|t| self.is_view_ty(t)) {
                                self.validate_return_origins(&ret_ev.origins, &e.span);
                            }
                        }
                        _ => {}
                    }
                    if !diverges {
                        match &mut joined_flow {
                            None => joined_flow = Some(arm_flow),
                            Some(jf) => jf.join_from(&arm_flow),
                        }
                    }
                }
                if let Some(jf) = joined_flow {
                    *flow = jf;
                }
                combined.unwrap_or_default()
            }
            ExprKind::Unsafe(b) | ExprKind::Comptime(b) | ExprKind::Block(b) => {
                let tail_view_escapes = escaping_context
                    || self.expr_ty(&expr.span).is_some_and(|t| self.is_view_ty(t));
                let mut ev = self.check_block(
                    module_id,
                    b,
                    bindings,
                    flow,
                    BlockCtx {
                        escaping_context,
                        tail_view_escapes,
                        is_fn_body: false,
                        is_loop_body: false,
                    },
                );
                self.check_block_expr_tail_escape(
                    b,
                    &mut ev,
                    &expr.span,
                    tail_view_escapes,
                    bindings,
                );
                ev
            }
            _ => ExprEval::default(),
        }
    }

    fn root_expr_ty(&self, mut expr: &Expr) -> Option<&'a Ty> {
        loop {
            match &expr.kind {
                ExprKind::Field { base, .. } | ExprKind::Index { base, .. } => expr = base,
                ExprKind::Tuple(elems) if elems.len() == 1 => expr = &elems[0],
                ExprKind::Ident(_) | ExprKind::SelfRef => return self.expr_ty(&expr.span),
                _ => return None,
            }
        }
    }

    fn record_temp_sibling_views(&mut self, expr: &Expr, origins: &BTreeSet<Origin>) {
        if origins.is_empty() {
            return;
        }
        let roots = Self::origin_binding_ids(origins);
        if self
            .expr_ty(&expr.span)
            .is_some_and(|t| self.contains_mut_view_ty(t))
        {
            self.temp_mut_views.push((roots, expr.span.clone()));
        } else if self.expr_ty(&expr.span).is_some_and(|t| self.is_view_ty(t)) {
            self.temp_views.push((roots, expr.span.clone()));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn eval_call(
        &mut self,
        module_id: &str,
        expr: &Expr,
        callee: &Expr,
        args: &[CallArg],
        bindings: &BindingTable,
        flow: &mut FlowState,
        _escaping_context: bool,
    ) -> ExprEval {
        let is_ctor = self.is_value_ctor(callee);
        let finfo = if is_ctor {
            None
        } else {
            self.resolve_callee(module_id, callee)
        };
        let ret_ty = self.expr_ty(&expr.span);
        let ret_is_mut_view = ret_ty.is_some_and(|t| self.contains_mut_view_ty(t));
        let ret_is_view = ret_ty.is_some_and(|t| self.is_view_ty(t));
        let mut derived = BTreeSet::new();

        let prev_mut_len = self.temp_mut_views.len();
        let prev_views_len = self.temp_views.len();

        // Check receiver if method/field call on a typed receiver expression
        if let ExprKind::Field { base, .. } = &callee.kind {
            if let Some(base_ty) = self.expr_ty(&base.span) {
                let recv_is_mut = finfo
                    .and_then(|f| f.params.first())
                    .is_some_and(|p| p.is_self && p.mode == ParamMode::Inout);
                if recv_is_mut {
                    if let Some((root_id, root_name)) = self.root_binding(base, bindings) {
                        self.check_mutation_against_live_views(
                            root_id, &root_name, &base.span, bindings, flow,
                        );
                    }
                }
                let recv_eval = self.eval_expr(module_id, base, bindings, flow, false, recv_is_mut);
                self.record_temp_sibling_views(base, &recv_eval.origins);
                if ret_is_view {
                    if ret_is_mut_view {
                        let base_is_mut_view = Self::is_mut_view_ty(base_ty);
                        if base_is_mut_view {
                            derived.extend(recv_eval.origins.iter().cloned());
                        }
                        if let Some((root_id, root_name)) = self.root_binding(base, bindings) {
                            let root_is_builtin_ptr_view = self
                                .root_expr_ty(base)
                                .is_some_and(Self::is_builtin_ptr_view_ty);
                            let base_is_user_view =
                                self.is_view_ty(base_ty) && !Self::is_builtin_ptr_view_ty(base_ty);
                            if base_is_mut_view {
                                if flow.borrow_or_inout_param_ids.contains(&root_id) {
                                    derived.insert(Origin::ParamDirect(root_id, root_name));
                                } else {
                                    derived.insert(Origin::LocalDirect(root_id, root_name));
                                }
                            } else if !self.is_view_ty(base_ty) {
                                // e.g. `mr.v.at_mut(0)` or `b.items.at_mut(0)` or `v.at_mut(0)`
                                if recv_eval
                                    .origins
                                    .iter()
                                    .any(|o| matches!(o, Origin::ViewSelfStorage(_, _)))
                                    || (root_is_builtin_ptr_view && !recv_eval.origins.is_empty())
                                {
                                    derived.extend(recv_eval.origins.iter().cloned());
                                } else if flow.borrow_or_inout_param_ids.contains(&root_id) {
                                    derived.insert(Origin::ParamDirect(root_id, root_name));
                                } else {
                                    derived.insert(Origin::LocalDirect(root_id, root_name));
                                }
                            } else if base_is_user_view {
                                if flow.param_ids.contains(&root_id) {
                                    derived.insert(Origin::ViewSelfStorage(root_id, root_name));
                                } else {
                                    derived.insert(Origin::LocalDirect(root_id, root_name));
                                }
                            } else {
                                derived.extend(recv_eval.origins.iter().cloned());
                            }
                        } else if !base_is_mut_view && !self.is_view_ty(base_ty) {
                            // Temporary receiver e.g. `Vec.new().as_mut_slice()`
                            if !recv_eval.origins.is_empty() {
                                derived.extend(recv_eval.origins.iter().cloned());
                            } else if !self.is_trivial_ty(base_ty) {
                                derived.insert(self.fresh_temp_origin("<temporary>"));
                            }
                        }
                    } else if !recv_eval.origins.is_empty() {
                        // Content-Origin Derivation Rule (§4.4 #2)
                        derived.extend(recv_eval.origins);
                    } else if !self.is_view_ty(base_ty) && !self.is_trivial_ty(base_ty) {
                        // Temporary non-view, non-trivial receiver e.g. `String.new().as_str()`
                        derived.insert(self.fresh_temp_origin("<temporary>"));
                    }
                }
            }
        } else if !is_ctor {
            let callee_eval = self.eval_expr(module_id, callee, bindings, flow, false, false);
            if ret_is_view && finfo.is_none() {
                derived.extend(callee_eval.closure_ret_origins);
            }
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
            let arg_is_fn = matches!(self.expr_ty(&arg.value.span), Some(Ty::Fn { .. }));
            let arg_escaping = mode == ParamMode::Take || (is_ctor && (!ret_is_view || arg_is_fn));

            let is_mut_arg = arg.is_inout || mode == ParamMode::Inout;
            if is_mut_arg {
                if let Some((root_id, root_name)) = self.root_binding(&arg.value, bindings) {
                    self.check_mutation_against_live_views(
                        root_id, &root_name, &arg.span, bindings, flow,
                    );
                }
            }
            let arg_eval = self.eval_expr(
                module_id,
                &arg.value,
                bindings,
                flow,
                arg_escaping,
                is_mut_arg,
            );
            self.record_temp_sibling_views(&arg.value, &arg_eval.origins);

            if ret_is_view && mode != ParamMode::Take {
                if let Some(arg_ty) = self.expr_ty(&arg.value.span) {
                    if !self.is_trivial_ty(arg_ty) {
                        if !arg_eval.origins.is_empty() {
                            derived.extend(arg_eval.origins);
                        } else if !self.is_view_ty(arg_ty) {
                            derived.insert(self.fresh_temp_origin("<temporary>"));
                        }
                    }
                    if ret_is_mut_view && is_mut_arg && Self::is_mut_view_ty(arg_ty) {
                        if let Some((root_id, root_name)) = self.root_binding(&arg.value, bindings)
                        {
                            if flow.borrow_or_inout_param_ids.contains(&root_id) {
                                derived.insert(Origin::ParamDirect(root_id, root_name));
                            } else {
                                derived.insert(Origin::LocalDirect(root_id, root_name));
                            }
                        }
                    }
                } else {
                    derived.extend(arg_eval.origins);
                }
            }
        }

        self.temp_mut_views.truncate(prev_mut_len);
        self.temp_views.truncate(prev_views_len);

        ExprEval::from_origins(derived)
    }

    #[allow(clippy::too_many_arguments)]
    fn eval_closure(
        &mut self,
        module_id: &str,
        expr: &Expr,
        params: &[ClosureParam],
        body: &Expr,
        bindings: &BindingTable,
        flow: &mut FlowState,
        escaping_context: bool,
    ) -> ExprEval {
        let (param_tys, ret_is_view) = match self.expr_ty(&expr.span) {
            Some(Ty::Fn {
                params: ps, ret, ..
            }) => (ps.clone(), self.is_view_ty(&ret.ty)),
            _ => (vec![], false),
        };

        let mut closure_param_ids = BTreeSet::new();
        let mut closure_locals = BTreeSet::new();
        let mut inner_flow = flow.clone();

        for (i, cp) in params.iter().enumerate() {
            if let Some(pid) = bindings.binding_for_pat(&cp.span) {
                let (pmode, pty) = param_tys.get(i).cloned().unwrap_or((
                    if cp.is_inout {
                        ParamMode::Inout
                    } else {
                        ParamMode::Borrow
                    },
                    Ty::Error,
                ));
                self.init_param_binding(pid, &cp.name, pmode, &pty, &mut inner_flow);
                closure_param_ids.insert(pid);
                if pmode == ParamMode::Take {
                    closure_locals.insert(pid);
                }
            }
        }

        Self::collect_inner_declared_bindings(body, bindings, &mut closure_locals);
        let mut inner_declared = closure_param_ids.clone();
        inner_declared.extend(&closure_locals);

        let (captures, env_origins) = self.analyze_closure_captures(
            module_id,
            expr,
            body,
            &inner_declared,
            bindings,
            &inner_flow,
        );
        if escaping_context && !captures.is_empty() {
            self.emit_closure_captures(&captures, &expr.span);
        }

        self.closure_ctx_stack.push(ClosureCtx {
            closure_locals,
            closure_params: closure_param_ids,
            ret_is_view,
            collected_ret_origins: BTreeSet::new(),
        });

        let body_eval = self.eval_expr(module_id, body, bindings, &mut inner_flow, true, false);
        if ret_is_view {
            self.validate_return_origins(&body_eval.origins, &body.span);
        }
        let ctx = self.closure_ctx_stack.pop().unwrap();
        let ret_origins = ctx.collected_ret_origins;

        // Propagate any mutations/assignments to outer state cleanly
        flow.join_existing_from(&inner_flow);

        ExprEval {
            origins: BTreeSet::new(),
            closure_captures: captures,
            closure_ret_origins: ret_origins,
            closure_env_origins: env_origins,
            elem_evals: None,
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

    fn analyze_closure_captures(
        &self,
        module_id: &str,
        closure_expr: &Expr,
        body: &Expr,
        inner_declared: &BTreeSet<BindingId>,
        bindings: &BindingTable,
        flow: &FlowState,
    ) -> (BTreeSet<String>, BTreeSet<Origin>) {
        let mut walk = CaptureWalk {
            checker: self,
            module_id,
            closure_end: closure_expr.span.end,
            inner_declared,
            bindings,
            flow,
            captures: BTreeSet::new(),
            env_origins: BTreeSet::new(),
        };
        walk.visit_expr(body, false);
        (walk.captures, walk.env_origins)
    }
}

struct CaptureWalk<'a, 'b> {
    checker: &'b ViewChecker<'a>,
    module_id: &'b str,
    closure_end: usize,
    inner_declared: &'b BTreeSet<BindingId>,
    bindings: &'b BindingTable,
    flow: &'b FlowState,
    captures: BTreeSet<String>,
    env_origins: BTreeSet<Origin>,
}

impl<'a, 'b> CaptureWalk<'a, 'b> {
    fn record_outer_ref(
        &mut self,
        id: BindingId,
        name: &str,
        expr_span: &Span,
        is_mut: bool,
        in_move_pos: bool,
    ) {
        if self.inner_declared.contains(&id) {
            return;
        }
        let is_view = self.flow.var_is_view.get(&id).copied().unwrap_or(false);
        let is_shared = self.flow.var_is_shared.get(&id).copied().unwrap_or(false);
        let is_trivial = self
            .checker
            .expr_ty(expr_span)
            .is_some_and(|t| self.checker.is_trivial_ty(t));
        let is_borrow_param = self.flow.borrow_or_inout_param_ids.contains(&id);
        let used_after_closure =
            self.bindings.last_use.get(&id).copied().unwrap_or(0) > self.closure_end;

        if is_mut
            || is_view
            || (!is_trivial
                && !is_shared
                && (is_borrow_param || !in_move_pos || used_after_closure))
        {
            self.captures.insert(name.to_string());
        }

        if is_view || is_mut || (!is_trivial && !is_shared) {
            if let Some(origs) = self.flow.origins.get(&id) {
                self.env_origins.extend(origs.iter().cloned());
            }
        }
        if let Some(caps) = self.flow.closure_captures.get(&id) {
            self.captures.extend(caps.iter().cloned());
        }
        if let Some(env_origs) = self.flow.closure_env_origins.get(&id) {
            self.env_origins.extend(env_origs.iter().cloned());
        }
    }

    fn visit_expr(&mut self, expr: &Expr, in_move_pos: bool) {
        match &expr.kind {
            ExprKind::Ident(n) => {
                if let Some(id) = self.bindings.binding_for_expr(&expr.span) {
                    self.record_outer_ref(id, n, &expr.span, false, in_move_pos);
                }
            }
            ExprKind::SelfRef => {
                if let Some(id) = self.bindings.binding_for_expr(&expr.span) {
                    self.record_outer_ref(id, "self", &expr.span, false, in_move_pos);
                }
            }
            ExprKind::Call { callee, args } => {
                let is_ctor = self.checker.is_value_ctor(callee);
                let finfo = if is_ctor {
                    None
                } else {
                    self.checker.resolve_callee(self.module_id, callee)
                };
                if let ExprKind::Field { base, .. } = &callee.kind {
                    if self.checker.expr_ty(&base.span).is_some() {
                        let recv_is_mut = finfo
                            .and_then(|f| f.params.first())
                            .is_some_and(|p| p.is_self && p.mode == ParamMode::Inout);
                        if recv_is_mut {
                            if let Some((rid, rname)) =
                                self.checker.root_binding(base, self.bindings)
                            {
                                self.record_outer_ref(rid, &rname, &base.span, true, false);
                            }
                        }
                        self.visit_expr(base, false);
                    }
                } else if !is_ctor {
                    self.visit_expr(callee, false);
                }

                let param_modes: Vec<(Option<&str>, ParamMode)> = if let Some(f) = finfo {
                    f.params
                        .iter()
                        .filter(|p| !p.is_self)
                        .map(|p| (p.name.as_deref(), p.mode))
                        .collect()
                } else if let Some(Ty::Fn { params, .. }) = self.checker.expr_ty(&callee.span) {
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
                    let mode = matched_mode.unwrap_or(if a.is_inout {
                        ParamMode::Inout
                    } else {
                        ParamMode::Borrow
                    });
                    if a.is_inout || mode == ParamMode::Inout {
                        if let Some((rid, rname)) =
                            self.checker.root_binding(&a.value, self.bindings)
                        {
                            self.record_outer_ref(rid, &rname, &a.value.span, true, false);
                        }
                    }
                    let arg_move = mode == ParamMode::Take || is_ctor;
                    self.visit_expr(&a.value, arg_move);
                }
            }
            ExprKind::Unary { expr: e, .. }
            | ExprKind::Field { base: e, .. }
            | ExprKind::Await(e)
            | ExprKind::Try(e)
            | ExprKind::Closure { body: e, .. } => self.visit_expr(e, false),
            ExprKind::Binary { lhs, rhs, .. }
            | ExprKind::Index {
                base: lhs,
                index: rhs,
            } => {
                self.visit_expr(lhs, false);
                self.visit_expr(rhs, false);
            }
            ExprKind::ArrayRepeat { elem, count } => {
                self.visit_expr(elem, true);
                self.visit_expr(count, false);
            }
            ExprKind::Tuple(es) | ExprKind::Array(es) => {
                for e in es {
                    self.visit_expr(e, in_move_pos);
                }
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                self.visit_expr(cond, false);
                self.visit_block(then_block);
                if let Some(eb) = else_branch {
                    self.visit_expr(eb, in_move_pos);
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.visit_expr(scrutinee, false);
                for arm in arms {
                    match &arm.body {
                        ArmBody::Expr(e) => self.visit_expr(e, in_move_pos),
                        ArmBody::Fail(e) | ArmBody::Return(Some(e)) => self.visit_expr(e, true),
                        _ => {}
                    }
                }
            }
            ExprKind::Unsafe(b) | ExprKind::Comptime(b) | ExprKind::Block(b) => {
                self.visit_block(b);
            }
            _ => {}
        }
    }

    fn visit_block(&mut self, block: &Block) {
        let len = block.stmts.len();
        for (idx, s) in block.stmts.iter().enumerate() {
            let is_last = idx + 1 == len;
            match &s.kind {
                StmtKind::Let { value, .. }
                | StmtKind::Return(Some(value))
                | StmtKind::Fail(value) => {
                    self.visit_expr(value, true);
                }
                StmtKind::Expr(e) => self.visit_expr(e, is_last),
                StmtKind::While { cond, body, .. } => {
                    self.visit_expr(cond, false);
                    self.visit_block(body);
                }
                StmtKind::For {
                    is_inout,
                    iter,
                    body,
                    ..
                } => {
                    if *is_inout {
                        if let Some((rid, rname)) = self.checker.root_binding(iter, self.bindings) {
                            self.record_outer_ref(rid, &rname, &iter.span, true, false);
                        }
                    }
                    self.visit_expr(iter, false);
                    self.visit_block(body);
                }
                StmtKind::With { bindings: ws, body } => {
                    for b in ws {
                        if b.is_inout {
                            if let Some((rid, rname)) =
                                self.checker.root_binding(&b.value, self.bindings)
                            {
                                self.record_outer_ref(rid, &rname, &b.value.span, true, false);
                            }
                        }
                        self.visit_expr(&b.value, false);
                    }
                    self.visit_block(body);
                }
                StmtKind::Assign { target, value } => {
                    if let Some((rid, rname)) = self.checker.root_binding(target, self.bindings) {
                        self.record_outer_ref(rid, &rname, &target.span, true, false);
                    }
                    self.visit_expr(target, false);
                    self.visit_expr(value, true);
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
    fn allows_zero_alloc_lexer_and_all_self_contained_spec_programs() {
        let specs = [
            include_str!("../../../spec/examples/valid/01_ledger_contract.faro"),
            include_str!("../../../spec/examples/valid/02_view_lexer.faro"),
            include_str!("../../../spec/examples/valid/05_systems_static_ffi.faro"),
            include_str!("../../../spec/examples/valid/06_kernel_uart.faro"),
            include_str!("../../../spec/examples/valid/08_ui_counter_view.faro"),
            include_str!("../../../spec/examples/valid/09_verify_find.faro"),
        ];
        for (idx, src) in specs.iter().enumerate() {
            let diags = run_views(src);
            assert!(diags.is_empty(), "spec #{idx} failed: {diags:#?}");
        }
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

    #[test]
    fn finding_1_tail_expressions_with_blocks_if_blocks_and_closures() {
        let bad_tails = r#"
pub cap Log { fn emit(self) }
pub struct NoopLog {}
impl Log for NoopLog { fn emit(self) {} }
pub fn tail_local() -> str uses [Alloc] {
    let s: String = String.new()
    s.as_str()
}
pub fn tail_with() -> str uses [Alloc] {
    let s: String = String.new()
    let lg = NoopLog()
    with { Log: lg } {
        s.as_str()
    }
}
pub fn tail_if(cond: bool, p: str) -> str uses [Alloc] {
    if cond {
        let s: String = String.new()
        s.as_str()
    } else {
        p
    }
}
pub fn tail_block() -> str uses [Alloc] {
    let x = {
        let s: String = String.new()
        s.as_str()
    }
    return x
}
pub fn store_cb(take cb: fn() -> usize) {}
pub fn tail_if_closure(s: str) {
    store_cb(if true { || s.len() } else { || 0 })
}
"#;
        let diags = run_views(bad_tails);
        let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(
            codes
                .iter()
                .filter(|&&c| c == "E_VIEW_ESCAPES_LOCAL")
                .count(),
            4,
            "{diags:#?}"
        );
        assert!(codes.contains(&"E_ESCAPING_CLOSURE_BORROW"), "{diags:#?}");
    }

    #[test]
    fn finding_2_take_param_is_local_direct_and_cannot_escape() {
        let bad_take = r#"
pub fn bad_take_escape(take v: Vec<u64>) -> Slice<u64> {
    return v.as_slice()
}
"#;
        let diags = run_views(bad_take);
        assert!(
            diags.iter().any(|d| d.code == "E_VIEW_ESCAPES_LOCAL"),
            "{diags:#?}"
        );
    }

    #[test]
    fn finding_3_if_match_joins_loop_fixed_point_and_block_local_escapes() {
        let bad_cfg = r#"
pub fn bad_if_overwrite(cond: bool, p: str) -> str uses [Alloc] {
    let s: String = String.new()
    let mut sl = s.as_str()
    if cond {
        sl = p
    }
    return sl
}
pub fn bad_if_local_assign(cond: bool) -> usize uses [Alloc] {
    let mut sl: str = ""
    if cond {
        let s: String = String.new()
        sl = s.as_str()
    }
    return sl.len()
}
pub fn bad_loop_carried_borrow(inout v1: Vec<u64>, inout v2: Vec<u64>) -> usize {
    let mut sl = v1.as_slice()
    let mut i: usize = 0
    while i < 2 {
        let _n = sl.len()
        v2.push(1)
        sl = v2.as_slice()
        i = i + 1
    }
    return i
}
"#;
        let diags = run_views(bad_cfg);
        let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(
            codes
                .iter()
                .filter(|&&c| c == "E_VIEW_ESCAPES_LOCAL")
                .count(),
            2,
            "{diags:#?}"
        );
        assert!(codes.contains(&"E_BORROWED_BY_VIEW"), "{diags:#?}");
    }

    #[test]
    fn finding_4_closure_params_non_escaping_origins_and_propagation() {
        let ok = r#"
pub fn ok_non_escaping_closure_local_use() -> usize uses [Alloc] {
    let s: String = String.new()
    let f = || s.as_str()
    return f().len()
}
"#;
        assert!(run_views(ok).is_empty());

        let bad = r#"
pub fn bad_closure_return_local() -> str uses [Alloc] {
    let s: String = String.new()
    let f = || s.as_str()
    return f()
}
pub fn bad_closure_internal_local() -> usize uses [Alloc] {
    let f = || {
        let loc: String = String.new()
        loc.as_str()
    }
    return f().len()
}
pub fn bad_closure_freezes_captured_view() -> usize uses [Alloc] {
    let mut v: Vec<u64> = Vec.new()
    let sl = v.as_slice()
    let f = || sl.len()
    v.push(1)
    return f()
}
pub fn store_cb(take cb: fn() -> usize) {}
pub struct Handler {
    pub cb: fn() -> usize,
}
pub fn bad_if_assigned_closure(cond: bool, s: str) {
    let f = if cond { || s.len() } else { || 0 }
    store_cb(f)
}
pub fn bad_ctor_and_array_closure(s: str) {
    let _h = Handler(cb: || s.len())
    let _arr = [|| s.len()]
}
pub fn bad_borrow_param_in_escaping_closure(v: Vec<u64>) {
    store_cb(|| v.len())
}
"#;
        let diags = run_views(bad);
        let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(
            codes
                .iter()
                .filter(|&&c| c == "E_VIEW_ESCAPES_LOCAL")
                .count(),
            2,
            "{diags:#?}"
        );
        assert!(codes.contains(&"E_BORROWED_BY_VIEW"), "{diags:#?}");
        assert_eq!(
            codes
                .iter()
                .filter(|&&c| c == "E_ESCAPING_CLOSURE_BORROW")
                .count(),
            4,
            "{diags:#?}"
        );
    }

    #[test]
    fn finding_5_mut_view_exclusivity_chains_and_projection() {
        let ok = r#"
pub struct Holder {
    pub v: Vec<u64>,
}
pub fn ok_mutref_field_projection(inout mr: MutRef<Holder>) -> MutRef<u64> {
    return mr.v.at_mut(0)
}
pub fn ok_read_after_mut_last_use(inout v: Vec<u64>) -> u64 {
    let mr = v.at_mut(0)
    let _x = mr
    let r = v.at(0)
    let _y = r
    return 0
}
"#;
        let ok_diags = run_views(ok);
        assert!(ok_diags.is_empty(), "{ok_diags:#?}");

        let bad = r#"
pub struct Account {
    pub balance: u64,
}
pub fn bad_read_while_mut_ref_live(inout v: Vec<Account>) -> u64 {
    let mut mr = v.at_mut(0)
    let r = v.at(0)
    mr.balance = 999
    return r.balance
}
pub fn bad_mutate_mut_slice_while_slice_live(inout v: Vec<u64>) -> usize {
    let mut ms = v.as_mut_slice()
    let sl = v.as_slice()
    ms.swap(0, 1)
    return sl.len()
}
pub fn bad_chained_mut_escape() -> MutRef<u64> uses [Alloc] {
    let mut v: Vec<u64> = Vec.new()
    return v.as_mut_slice().at_mut(0)
}
pub struct Holder {
    pub v: Vec<u64>,
}
pub fn bad_mutref_field_uaf() -> u64 uses [Alloc] {
    let mut vec: Vec<Holder> = Vec.new()
    let mut mr = vec.at_mut(0)
    let m1 = mr.v.at_mut(0)
    vec.clear()
    let _k = m1
    return 0
}
pub fn pair_mut(inout a: MutRef<u64>, inout b: MutRef<u64>) {}
pub fn pair_vals(a: MutRef<u64>, b: MutRef<u64>) {}
pub fn bad_temp_mut_pair(inout v: Vec<u64>) {
    pair_vals(v.at_mut(0), v.at_mut(1))
}
"#;
        let diags = run_views(bad);
        let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_VIEW_ESCAPES_LOCAL"), "{diags:#?}");
        assert!(
            codes.iter().filter(|&&c| c == "E_BORROWED_BY_VIEW").count() >= 4,
            "{diags:#?}"
        );
    }

    #[test]
    fn finding_6_7_and_minor_temporaries_param_assign_tuple_and_for_borrow() {
        let ok = r#"
pub fn ok_tuple_destructure_and_param_assign(inout s: str, p: str) -> str uses [Alloc] {
    let loc: String = String.new()
    let (a, b) = (loc.as_str(), p)
    let _ = a
    s = s.trim()
    s = "static"
    return b
}
"#;
        let ok_diags = run_views(ok);
        assert!(ok_diags.is_empty(), "{ok_diags:#?}");

        let bad = r#"
pub view struct BufView {
    pub items: Vec<u64>,
}
pub fn make_vec() -> Vec<u64> uses [Alloc] {
    return Vec.new()
}
pub fn bad_temp_str() -> str uses [Alloc] {
    return String.new().as_str()
}
pub fn bad_temp_slice() -> Slice<u64> uses [Alloc] {
    return make_vec().as_slice()
}
pub fn bad_temp_view_field() -> Slice<u64> uses [Alloc] {
    return BufView(items: make_vec()).items.as_slice()
}
pub fn bad_temp_array(x: u32) -> Slice<u32> {
    return [1, x]
}
pub fn bad_param_whole_assign_local(inout s: str) uses [Alloc] {
    let loc: String = String.new()
    s = loc.as_str()
}
pub fn bad_param_whole_assign_other(inout s: str, other: str) {
    s = other
}
pub fn bad_for_borrow(inout v: Vec<String>) -> usize uses [Alloc] {
    for x in v {
        v.push(String.new())
        let _n = x.len()
    }
    return 0
}
"#;
        let diags = run_views(bad);
        let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(
            codes
                .iter()
                .filter(|&&c| c == "E_VIEW_ESCAPES_LOCAL")
                .count(),
            5,
            "{diags:#?}"
        );
        assert!(codes.contains(&"E_VIEW_ESCAPE_ASSIGN"), "{diags:#?}");
        assert!(codes.contains(&"E_BORROWED_BY_VIEW"), "{diags:#?}");
    }

    #[test]
    fn round3_tuple_merge_loop_closures_nested_closures_and_with_if_escapes() {
        let ok = r#"
pub fn ok_if_tuple_destructure(cond: bool, p: str) -> str uses [Alloc] {
    let loc1: String = String.new()
    let loc2: String = String.new()
    let (a, b) = if cond { (loc1.as_str(), p) } else { (loc2.as_str(), p) }
    let _ = a
    return b
}
"#;
        let ok_diags = run_views(ok);
        assert!(ok_diags.is_empty(), "{ok_diags:#?}");

        let bad = r#"
pub cap Log { fn emit(self) }
pub struct NoopLog {}
impl Log for NoopLog { fn emit(self) {} }
pub fn store_cb(take cb: fn() -> usize) {}
pub fn make_vec() -> Vec<u64> uses [Alloc] {
    return Vec.new()
}
pub fn bad_if_tuple_destructure(cond: bool, p: str) -> str uses [Alloc] {
    let loc1: String = String.new()
    let loc2: String = String.new()
    let (a, b) = if cond { (loc1.as_str(), p) } else { (p, loc2.as_str()) }
    let _ = a
    return b
}
pub fn bad_while_closure_capture(cond: bool, s: str) {
    let mut f = || 0
    while cond {
        f = || s.len()
    }
    store_cb(f)
}
pub fn bad_while_closure_ret(cond: bool, p: str) -> str uses [Alloc] {
    let mut f = || p
    let loc: String = String.new()
    while cond {
        f = || loc.as_str()
    }
    return f()
}
pub fn bad_nested_escaping_closure_call(s: str) {
    let f = || s.len()
    store_cb(|| f())
}
pub fn bad_loop_local_read_only_in_loop(cond: bool) -> usize uses [Alloc] {
    let mut sl: str = ""
    while cond {
        let _n = sl.len()
        let s: String = String.new()
        sl = s.as_str()
    }
    return 0
}
pub fn bad_with_tail_inner_local() -> str uses [Alloc] {
    let lg = NoopLog()
    with { Log: lg } {
        let s: String = String.new()
        s.as_str()
    }
}
pub fn bad_with_block_tail_inner_local() -> usize uses [Alloc] {
    let lg = NoopLog()
    let sl = {
        with { Log: lg } {
            let s: String = String.new()
            s.as_str()
        }
    }
    return sl.len()
}
pub fn bad_if_returned_closure_capturing_inner_local(cond: bool) -> usize uses [Alloc] {
    let f = if cond {
        let v = make_vec()
        || v.as_slice()
    } else {
        || Slice.empty()
    }
    return f().len()
}
"#;
        let diags = run_views(bad);
        let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(
            codes
                .iter()
                .filter(|&&c| c == "E_VIEW_ESCAPES_LOCAL")
                .count(),
            6,
            "expected 6 E_VIEW_ESCAPES_LOCAL in {diags:#?}"
        );
        assert_eq!(
            codes
                .iter()
                .filter(|&&c| c == "E_ESCAPING_CLOSURE_BORROW")
                .count(),
            2,
            "expected 2 E_ESCAPING_CLOSURE_BORROW in {diags:#?}"
        );
    }

    #[test]
    fn static_str_valued_blocks_still_check_their_subexpressions() {
        let bad_mut = r#"
pub fn bad() -> usize uses [Alloc] {
    let mut v: Vec<u64> = Vec.new()
    let sl = v.as_slice()
    let msg = {
        v.push(1)
        "ok"
    }
    return sl.len() + msg.len()
}
"#;
        let diags = run_views(bad_mut);
        assert!(
            diags.iter().any(|d| d.code == "E_BORROWED_BY_VIEW"),
            "{diags:#?}"
        );

        let bad_escape = r#"
pub fn store_cb(take cb: fn() -> usize) {}
pub fn bad(s: str) -> usize {
    let msg = {
        store_cb(|| s.len())
        "ok"
    }
    return msg.len()
}
"#;
        let diags = run_views(bad_escape);
        assert!(
            diags.iter().any(|d| d.code == "E_ESCAPING_CLOSURE_BORROW"),
            "{diags:#?}"
        );
    }

    #[test]
    fn with_tail_view_in_non_view_fn_does_not_escape() {
        let ok = r#"
pub cap Reader { fn read(self) -> u64 }
pub struct Dev { pub count: u64 }
impl Reader for Dev { fn read(self) -> u64 { return self.count } }
pub fn good() uses [Alloc] {
    let d = Dev(count: 1)
    with { Reader: d } {
        let s: String = String.new()
        s.as_str()
    }
}
"#;
        let diags = run_views(ok);
        assert!(diags.is_empty(), "{diags:#?}");
    }
}

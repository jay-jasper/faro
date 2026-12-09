use faro_diag::Span;
use faro_syntax::ast::*;
use faro_types::symbols::{type_head_name, FnInfo, SymbolTable};
use faro_types::ty::{PrimTy, Ty};
use faro_types::TypeCheckOutput;
use std::collections::{hash_map::Entry, BTreeSet, HashMap, HashSet};

/// Infer the exact set of error variants (or `<ErrType>.*` for opaque sources)
/// reachable from each function, `impl` method, and inline `mod` function in the workspace.
pub fn infer_exact_errors(
    parsed: &[(String, File)],
    typed: &TypeCheckOutput,
) -> HashMap<(String, String), BTreeSet<String>> {
    let mut inferer = ErrorInferer {
        typed,
        targets: Vec::new(),
        lookup_to_canonical: HashMap::new(),
        inherent_keys: HashSet::new(),
        inferred: HashMap::new(),
    };

    for (module_id, file) in parsed {
        inferer.collect_targets(module_id, None, &file.items);
    }

    inferer.run_fixed_point();
    inferer.inferred
}

struct FnTarget<'a> {
    canonical_key: (String, String),
    lookup_module_id: String,
    decl: &'a FnDecl,
}

enum ResolvedCallee<'a> {
    Fn {
        info: &'a FnInfo,
        canonical: Option<(String, String)>,
    },
}

#[derive(Clone, Default)]
struct ErrorScope {
    /// Stack of lexical scopes mapping local names to:
    /// - `Some(variants)` for tracked fallible/error bindings
    /// - `None` for non-error locals (shadowing any outer binding of the same name)
    scopes: Vec<HashMap<String, Option<BTreeSet<String>>>>,
}

impl ErrorScope {
    fn from_fn_params(params: &[Param]) -> Self {
        let mut top = HashMap::new();
        for p in params {
            if let Param::Named { name, .. } = p {
                if name != "_" && name != "None" {
                    top.insert(name.clone(), None);
                }
            }
        }
        Self { scopes: vec![top] }
    }

    fn push(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop(&mut self) {
        self.scopes.pop();
    }

    fn insert(&mut self, name: &str, errs: Option<BTreeSet<String>>) {
        if name == "_" || name == "None" {
            return;
        }
        if let Some(top) = self.scopes.last_mut() {
            top.insert(name.to_string(), errs);
        }
    }

    fn bind_non_error_pattern(&mut self, pat: &Pattern) {
        match &pat.kind {
            PatternKind::Ident(name) => self.insert(name, None),
            PatternKind::Tuple(elems) | PatternKind::Call { args: elems, .. } => {
                for elem in elems {
                    self.bind_non_error_pattern(elem);
                }
            }
            _ => {}
        }
    }

    fn contains_local(&self, name: &str) -> bool {
        self.scopes.iter().rev().any(|s| s.contains_key(name))
    }

    fn get_errors(&self, name: &str) -> Option<&BTreeSet<String>> {
        for scope in self.scopes.iter().rev() {
            if let Some(entry) = scope.get(name) {
                return entry.as_ref();
            }
        }
        None
    }

    fn merge_assign(&mut self, name: &str, errs: BTreeSet<String>) {
        for scope in self.scopes.iter_mut().rev() {
            if let Some(entry) = scope.get_mut(name) {
                match entry {
                    Some(existing) => existing.extend(errs),
                    None => *entry = Some(errs),
                }
                return;
            }
        }
    }
}

struct ErrorInferer<'a> {
    typed: &'a TypeCheckOutput,
    targets: Vec<FnTarget<'a>>,
    lookup_to_canonical: HashMap<(String, String), Option<(String, String)>>,
    inherent_keys: HashSet<(String, String)>,
    inferred: HashMap<(String, String), BTreeSet<String>>,
}

impl<'a> ErrorInferer<'a> {
    fn symbols(&self) -> &'a SymbolTable {
        &self.typed.symbols
    }

    fn lookup_canonical(&self, module_id: &str, key: &str) -> Option<(String, String)> {
        self.lookup_to_canonical
            .get(&(module_id.to_string(), key.to_string()))
            .and_then(Clone::clone)
    }

    fn span_key(span: &Span) -> (String, usize, usize) {
        (span.file.clone(), span.start, span.end)
    }

    fn expr_ty(&self, span: &Span) -> Option<&'a Ty> {
        self.typed.expr_types.get(&Self::span_key(span))
    }

    fn expr_errors(&self, span: &Span) -> Option<&'a BTreeSet<String>> {
        self.typed.expr_errors.get(&Self::span_key(span))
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

    fn is_enum_variant(&self, enum_name: &str, variant: &str) -> bool {
        self.symbols()
            .enums
            .get(enum_name)
            .is_some_and(|e| e.variants.contains_key(variant))
    }

    fn collect_targets(
        &mut self,
        file_module_id: &str,
        mod_prefix: Option<&str>,
        items: &'a [Item],
    ) {
        let lookup_module_id = match mod_prefix {
            Some(prefix) => format!("{file_module_id}::{prefix}"),
            None => file_module_id.to_string(),
        };

        for item in items {
            match &item.kind {
                ItemKind::Fn(f) => {
                    let fn_key = match mod_prefix {
                        Some(prefix) => format!("{prefix}::{}", f.sig.name),
                        None => f.sig.name.clone(),
                    };
                    let canonical = (file_module_id.to_string(), fn_key);
                    self.lookup_to_canonical.insert(
                        (lookup_module_id.clone(), f.sig.name.clone()),
                        Some(canonical.clone()),
                    );
                    self.inferred.entry(canonical.clone()).or_default();
                    self.targets.push(FnTarget {
                        canonical_key: canonical,
                        lookup_module_id: lookup_module_id.clone(),
                        decl: f,
                    });
                }
                ItemKind::Impl(imp) => {
                    let trait_name = imp.for_type.as_ref().map(|_| match &imp.target_or_trait {
                        TypeExpr::Named { path, .. } => path.segments.join("."),
                        _ => String::new(),
                    });
                    let for_name = imp.for_type.as_ref().and_then(|t| match t {
                        TypeExpr::Named { path, .. } => Some(path.segments.join(".")),
                        _ => None,
                    });
                    let recv_name = for_name.unwrap_or_else(|| match &imp.target_or_trait {
                        TypeExpr::Named { path, .. } => path.segments.join("."),
                        _ => String::new(),
                    });
                    for m in &imp.methods {
                        let method_key = format!("{recv_name}.{}", m.func.sig.name);
                        let canonical_raw = match &trait_name {
                            Some(tr) => format!("{tr} for {method_key}"),
                            None => method_key.clone(),
                        };
                        let fn_key = match mod_prefix {
                            Some(prefix) => format!("{prefix}::{canonical_raw}"),
                            None => canonical_raw,
                        };
                        let canonical = (file_module_id.to_string(), fn_key);
                        let ukey = (lookup_module_id.clone(), method_key);
                        if trait_name.is_none() {
                            self.inherent_keys.insert(ukey.clone());
                            self.lookup_to_canonical
                                .insert(ukey, Some(canonical.clone()));
                        } else if !self.inherent_keys.contains(&ukey) {
                            match self.lookup_to_canonical.entry(ukey) {
                                Entry::Vacant(e) => {
                                    e.insert(Some(canonical.clone()));
                                }
                                Entry::Occupied(mut e) => {
                                    // Ambiguous across multiple trait/cap impls on the same type.
                                    e.insert(None);
                                }
                            }
                        }
                        self.inferred.entry(canonical.clone()).or_default();
                        self.targets.push(FnTarget {
                            canonical_key: canonical,
                            lookup_module_id: lookup_module_id.clone(),
                            decl: &m.func,
                        });
                    }
                }
                ItemKind::Mod(m) => {
                    if let Some(sub_items) = &m.items {
                        let next_prefix = match mod_prefix {
                            Some(prefix) => format!("{prefix}::{}", m.name),
                            None => m.name.clone(),
                        };
                        self.collect_targets(file_module_id, Some(&next_prefix), sub_items);
                    }
                }
                _ => {}
            }
        }
    }

    fn run_fixed_point(&mut self) {
        loop {
            let mut changed = false;
            for target in &self.targets {
                let mut scopes = ErrorScope::from_fn_params(&target.decl.sig.params);
                let mut collected = BTreeSet::new();
                self.walk_block(
                    &target.lookup_module_id,
                    &target.decl.body,
                    &mut scopes,
                    &mut collected,
                );
                let entry = self
                    .inferred
                    .entry(target.canonical_key.clone())
                    .or_default();
                let before = entry.len();
                entry.extend(collected);
                if entry.len() != before {
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
    }

    fn walk_block(
        &self,
        lookup_module_id: &str,
        block: &Block,
        scopes: &mut ErrorScope,
        out: &mut BTreeSet<String>,
    ) {
        scopes.push();
        for stmt in &block.stmts {
            self.walk_stmt(lookup_module_id, stmt, scopes, out);
        }
        scopes.pop();
    }

    fn walk_stmt(
        &self,
        lookup_module_id: &str,
        stmt: &Stmt,
        scopes: &mut ErrorScope,
        out: &mut BTreeSet<String>,
    ) {
        match &stmt.kind {
            StmtKind::Let { pattern, value, .. } => {
                self.walk_expr(lookup_module_id, value, scopes, out);
                let val_errs = self
                    .expr_value_errors(lookup_module_id, value, scopes)
                    .or_else(|| self.non_result_wildcard_enum_errors(value));
                match &pattern.kind {
                    PatternKind::Ident(name) => scopes.insert(name, val_errs),
                    _ => scopes.bind_non_error_pattern(pattern),
                }
            }
            StmtKind::Fail(expr) => {
                self.walk_expr(lookup_module_id, expr, scopes, out);
                out.extend(self.fail_value_errors(lookup_module_id, expr, scopes));
            }
            StmtKind::Expr(expr) => self.walk_expr(lookup_module_id, expr, scopes, out),
            StmtKind::Return(Some(expr)) => self.walk_expr(lookup_module_id, expr, scopes, out),
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            StmtKind::While { cond, body, .. } => {
                self.walk_expr(lookup_module_id, cond, scopes, out);
                self.walk_block(lookup_module_id, body, scopes, out);
            }
            StmtKind::For {
                pattern,
                iter,
                body,
                ..
            } => {
                self.walk_expr(lookup_module_id, iter, scopes, out);
                scopes.push();
                scopes.bind_non_error_pattern(pattern);
                self.walk_block(lookup_module_id, body, scopes, out);
                scopes.pop();
            }
            StmtKind::With { bindings, body } => {
                for b in bindings {
                    self.walk_expr(lookup_module_id, &b.value, scopes, out);
                }
                self.walk_block(lookup_module_id, body, scopes, out);
            }
            StmtKind::Assign { target, value } => {
                self.walk_expr(lookup_module_id, target, scopes, out);
                self.walk_expr(lookup_module_id, value, scopes, out);
                if let ExprKind::Ident(name) = &Self::unwrap_parens(target).kind {
                    if let Some(errs) = self
                        .expr_value_errors(lookup_module_id, value, scopes)
                        .or_else(|| self.non_result_wildcard_enum_errors(value))
                    {
                        scopes.merge_assign(name, errs);
                    }
                }
            }
        }
    }

    fn walk_expr(
        &self,
        lookup_module_id: &str,
        expr: &Expr,
        scopes: &mut ErrorScope,
        out: &mut BTreeSet<String>,
    ) {
        match &expr.kind {
            ExprKind::Ident(_)
            | ExprKind::SelfRef
            | ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Str(_)
            | ExprKind::Char(_)
            | ExprKind::Bool(_)
            | ExprKind::Error => {}
            ExprKind::Tuple(es) | ExprKind::Array(es) => {
                for e in es {
                    self.walk_expr(lookup_module_id, e, scopes, out);
                }
            }
            ExprKind::ArrayRepeat { elem, count } => {
                self.walk_expr(lookup_module_id, elem, scopes, out);
                self.walk_expr(lookup_module_id, count, scopes, out);
            }
            ExprKind::Unary { expr: inner, .. }
            | ExprKind::Field { base: inner, .. }
            | ExprKind::Await(inner) => {
                self.walk_expr(lookup_module_id, inner, scopes, out);
            }
            ExprKind::Try(inner) => {
                self.walk_expr(lookup_module_id, inner, scopes, out);
                let errs = self
                    .expr_value_errors(lookup_module_id, inner, scopes)
                    .or_else(|| self.wildcard_expr_errors(&inner.span))
                    .unwrap_or_default();
                out.extend(errs);
            }
            ExprKind::Binary { lhs, rhs, .. }
            | ExprKind::Index {
                base: lhs,
                index: rhs,
            } => {
                self.walk_expr(lookup_module_id, lhs, scopes, out);
                self.walk_expr(lookup_module_id, rhs, scopes, out);
            }
            ExprKind::Call { callee, args } => {
                for a in args {
                    self.walk_expr(lookup_module_id, &a.value, scopes, out);
                }
                self.walk_expr(lookup_module_id, callee, scopes, out);
            }
            // Closures do not leak `fail` or `?` from their body into the enclosing function.
            ExprKind::Closure { .. } => {}
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                self.walk_expr(lookup_module_id, cond, scopes, out);
                self.walk_block(lookup_module_id, then_block, scopes, out);
                if let Some(eb) = else_branch {
                    self.walk_expr(lookup_module_id, eb, scopes, out);
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.walk_expr(lookup_module_id, scrutinee, scopes, out);
                let scrut_errs = self.scrutinee_errors(lookup_module_id, scrutinee, scopes);
                let is_result = self.is_result_scrutinee(scrutinee);
                let mut handled_variants = BTreeSet::new();

                for arm in arms {
                    scopes.push();
                    self.bind_match_arm_pattern(
                        &arm.pattern,
                        is_result,
                        scrut_errs.as_ref(),
                        &mut handled_variants,
                        scopes,
                    );
                    match &arm.body {
                        ArmBody::Expr(e) => self.walk_expr(lookup_module_id, e, scopes, out),
                        ArmBody::Fail(e) => {
                            self.walk_expr(lookup_module_id, e, scopes, out);
                            out.extend(self.fail_value_errors(lookup_module_id, e, scopes));
                        }
                        ArmBody::Return(Some(e)) => {
                            self.walk_expr(lookup_module_id, e, scopes, out);
                        }
                        ArmBody::Return(None) | ArmBody::Break | ArmBody::Continue => {}
                    }
                    scopes.pop();
                }
            }
            ExprKind::Unsafe(b) | ExprKind::Comptime(b) | ExprKind::Block(b) => {
                self.walk_block(lookup_module_id, b, scopes, out);
            }
        }
    }

    fn bind_match_arm_pattern(
        &self,
        pat: &Pattern,
        is_result: bool,
        scrut_errs: Option<&BTreeSet<String>>,
        handled_variants: &mut BTreeSet<String>,
        scopes: &mut ErrorScope,
    ) {
        if is_result {
            if let PatternKind::Call { path, args } = &pat.kind {
                if path.len() == 1 && path[0] == "Err" {
                    if let Some(inner_pat) = args.first() {
                        match &inner_pat.kind {
                            PatternKind::Ident(name) if name != "None" && name != "_" => {
                                let narrowed = scrut_errs
                                    .map(|errs| self.narrow_error_set(errs, handled_variants));
                                scopes.insert(name, narrowed);
                            }
                            PatternKind::Path(segs) if segs.len() == 2 => {
                                if self.is_enum_variant(&segs[0], &segs[1]) {
                                    handled_variants.insert(format!("{}.{}", segs[0], segs[1]));
                                }
                            }
                            PatternKind::Call {
                                path: epath,
                                args: eargs,
                            } if epath.len() == 2 => {
                                if self.is_enum_variant(&epath[0], &epath[1])
                                    && eargs.iter().all(is_irrefutable_pattern)
                                {
                                    handled_variants.insert(format!("{}.{}", epath[0], epath[1]));
                                }
                                for arg in eargs {
                                    scopes.bind_non_error_pattern(arg);
                                }
                            }
                            _ => scopes.bind_non_error_pattern(inner_pat),
                        }
                    }
                    return;
                }
            }
            scopes.bind_non_error_pattern(pat);
            return;
        }

        match &pat.kind {
            PatternKind::Path(segs) if segs.len() == 2 => {
                if self.is_enum_variant(&segs[0], &segs[1]) {
                    handled_variants.insert(format!("{}.{}", segs[0], segs[1]));
                }
            }
            PatternKind::Call { path, args } if path.len() == 2 => {
                if self.is_enum_variant(&path[0], &path[1])
                    && args.iter().all(is_irrefutable_pattern)
                {
                    handled_variants.insert(format!("{}.{}", path[0], path[1]));
                }
                for arg in args {
                    scopes.bind_non_error_pattern(arg);
                }
            }
            PatternKind::Ident(name) if name != "None" && name != "_" => {
                if let Some(errs) = scrut_errs {
                    let narrowed = self.narrow_error_set(errs, handled_variants);
                    scopes.insert(name, Some(narrowed));
                } else {
                    scopes.insert(name, None);
                }
            }
            _ => scopes.bind_non_error_pattern(pat),
        }
    }

    fn narrow_error_set(
        &self,
        scrut_errs: &BTreeSet<String>,
        handled_variants: &BTreeSet<String>,
    ) -> BTreeSet<String> {
        if handled_variants.is_empty() {
            return scrut_errs.clone();
        }
        let mut out = BTreeSet::new();
        for entry in scrut_errs {
            if let Some(enum_name) = entry.strip_suffix(".*") {
                let prefix = format!("{enum_name}.");
                let has_handled_for_enum =
                    handled_variants.iter().any(|hv| hv.starts_with(&prefix));
                if has_handled_for_enum {
                    if let Some(einfo) = self.symbols().enums.get(enum_name) {
                        for vname in einfo.variants.keys() {
                            let full = format!("{enum_name}.{vname}");
                            if !handled_variants.contains(&full) {
                                out.insert(full);
                            }
                        }
                        continue;
                    }
                }
                out.insert(entry.clone());
            } else if !handled_variants.contains(entry) {
                out.insert(entry.clone());
            }
        }
        out
    }

    fn is_result_scrutinee(&self, scrutinee: &Expr) -> bool {
        let unwrapped = Self::unwrap_parens(scrutinee);
        self.expr_errors(&scrutinee.span).is_some() || self.expr_errors(&unwrapped.span).is_some()
    }

    fn scrutinee_errors(
        &self,
        lookup_module_id: &str,
        scrutinee: &Expr,
        scopes: &ErrorScope,
    ) -> Option<BTreeSet<String>> {
        self.expr_value_errors(lookup_module_id, scrutinee, scopes)
            .or_else(|| self.wildcard_enum_ty_errors(&scrutinee.span))
            .or_else(|| self.wildcard_enum_ty_errors(&Self::unwrap_parens(scrutinee).span))
    }

    fn wildcard_expr_errors(&self, span: &Span) -> Option<BTreeSet<String>> {
        let errs = self.expr_errors(span)?;
        if errs.is_empty() {
            None
        } else {
            Some(errs.iter().map(|e| format!("{e}.*")).collect())
        }
    }

    fn wildcard_enum_ty_errors(&self, span: &Span) -> Option<BTreeSet<String>> {
        match self.expr_ty(span)? {
            Ty::Named { name, .. } if self.symbols().enums.contains_key(name) => {
                Some(BTreeSet::from([format!("{name}.*")]))
            }
            Ty::ErrorUnion(es) if !es.is_empty() => {
                Some(es.iter().map(|e| format!("{e}.*")).collect())
            }
            _ => None,
        }
    }

    fn non_result_wildcard_enum_errors(&self, expr: &Expr) -> Option<BTreeSet<String>> {
        let unwrapped = Self::unwrap_parens(expr);
        if self.expr_errors(&expr.span).is_some() || self.expr_errors(&unwrapped.span).is_some() {
            return None;
        }
        self.wildcard_enum_ty_errors(&expr.span)
            .or_else(|| self.wildcard_enum_ty_errors(&unwrapped.span))
    }

    fn block_tail_wildcard_enum_errors(&self, block: &Block) -> Option<BTreeSet<String>> {
        let Some(Stmt {
            kind: StmtKind::Expr(tail),
            ..
        }) = block.stmts.last()
        else {
            return None;
        };
        self.non_result_wildcard_enum_errors(tail)
    }

    fn fail_value_errors(
        &self,
        lookup_module_id: &str,
        expr: &Expr,
        scopes: &ErrorScope,
    ) -> BTreeSet<String> {
        if let Some(errs) = self.expr_value_errors(lookup_module_id, expr, scopes) {
            return errs;
        }
        self.wildcard_enum_ty_errors(&expr.span)
            .or_else(|| self.wildcard_enum_ty_errors(&Self::unwrap_parens(expr).span))
            .unwrap_or_default()
    }

    fn expr_value_errors(
        &self,
        lookup_module_id: &str,
        expr: &Expr,
        scopes: &ErrorScope,
    ) -> Option<BTreeSet<String>> {
        let expr = Self::unwrap_parens(expr);
        match &expr.kind {
            ExprKind::Await(inner) => self.expr_value_errors(lookup_module_id, inner, scopes),
            ExprKind::Ident(name) => {
                if let Some(errs) = scopes.get_errors(name) {
                    return Some(errs.clone());
                }
                self.wildcard_expr_errors(&expr.span)
            }
            ExprKind::Field { base, field } => {
                if let ExprKind::Ident(ename) = &Self::unwrap_parens(base).kind {
                    if !scopes.contains_local(ename) && self.is_enum_variant(ename, field) {
                        return Some(BTreeSet::from([format!("{ename}.{field}")]));
                    }
                }
                self.wildcard_expr_errors(&expr.span)
            }
            ExprKind::Call { callee, .. } => {
                if let ExprKind::Field { base, field } = &Self::unwrap_parens(callee).kind {
                    if let ExprKind::Ident(ename) = &Self::unwrap_parens(base).kind {
                        if !scopes.contains_local(ename) && self.is_enum_variant(ename, field) {
                            return Some(BTreeSet::from([format!("{ename}.{field}")]));
                        }
                    }
                }
                if let Some(ResolvedCallee::Fn { info, canonical }) =
                    self.resolve_callee(lookup_module_id, callee, scopes)
                {
                    if let Some(key) = canonical {
                        if info.ret.errors.is_empty() {
                            return None;
                        }
                        return Some(self.inferred.get(&key).cloned().unwrap_or_default());
                    }
                    let mut errs = self.wildcard_expr_errors(&expr.span).unwrap_or_default();
                    if errs.is_empty() && !info.ret.errors.is_empty() {
                        errs = info.ret.errors.iter().map(|e| format!("{e}.*")).collect();
                    }
                    return if errs.is_empty() { None } else { Some(errs) };
                }
                self.wildcard_expr_errors(&expr.span)
            }
            ExprKind::If {
                then_block,
                else_branch,
                ..
            } => {
                let is_non_result = self.expr_errors(&expr.span).is_none();
                let then_errs = self
                    .block_value_errors(lookup_module_id, then_block, scopes)
                    .or_else(|| {
                        if is_non_result {
                            self.block_tail_wildcard_enum_errors(then_block)
                        } else {
                            None
                        }
                    });
                let else_errs = else_branch.as_ref().and_then(|eb| {
                    self.expr_value_errors(lookup_module_id, eb, scopes)
                        .or_else(|| {
                            if is_non_result {
                                self.non_result_wildcard_enum_errors(eb)
                            } else {
                                None
                            }
                        })
                });
                match (then_errs, else_errs) {
                    (Some(mut a), Some(b)) => {
                        a.extend(b);
                        Some(a)
                    }
                    (Some(a), None) | (None, Some(a)) => Some(a),
                    (None, None) => self.wildcard_expr_errors(&expr.span),
                }
            }
            ExprKind::Block(b) | ExprKind::Unsafe(b) | ExprKind::Comptime(b) => self
                .block_value_errors(lookup_module_id, b, scopes)
                .or_else(|| {
                    if self.expr_errors(&expr.span).is_none() {
                        self.non_result_wildcard_enum_errors(expr)
                    } else {
                        None
                    }
                })
                .or_else(|| self.wildcard_expr_errors(&expr.span)),
            ExprKind::Match { scrutinee, arms } => {
                let scrut_errs = self.scrutinee_errors(lookup_module_id, scrutinee, scopes);
                let is_result = self.is_result_scrutinee(scrutinee);
                let is_non_result = self.expr_errors(&expr.span).is_none();
                let mut handled_variants = BTreeSet::new();
                let mut temp_scopes = scopes.clone();
                let mut merged: Option<BTreeSet<String>> = None;

                for arm in arms {
                    temp_scopes.push();
                    self.bind_match_arm_pattern(
                        &arm.pattern,
                        is_result,
                        scrut_errs.as_ref(),
                        &mut handled_variants,
                        &mut temp_scopes,
                    );
                    if let ArmBody::Expr(e) = &arm.body {
                        if let Some(errs) = self
                            .expr_value_errors(lookup_module_id, e, &temp_scopes)
                            .or_else(|| {
                                if is_non_result {
                                    self.non_result_wildcard_enum_errors(e)
                                } else {
                                    None
                                }
                            })
                        {
                            merged.get_or_insert_with(BTreeSet::new).extend(errs);
                        }
                    }
                    temp_scopes.pop();
                }

                merged.or_else(|| self.wildcard_expr_errors(&expr.span))
            }
            ExprKind::Try(_) => None,
            _ => self.wildcard_expr_errors(&expr.span),
        }
    }

    fn block_value_errors(
        &self,
        lookup_module_id: &str,
        block: &Block,
        scopes: &ErrorScope,
    ) -> Option<BTreeSet<String>> {
        let mut temp_scopes = scopes.clone();
        temp_scopes.push();
        let len = block.stmts.len();
        let mut result = None;
        for (i, stmt) in block.stmts.iter().enumerate() {
            let is_last = i + 1 == len;
            match &stmt.kind {
                StmtKind::Let { pattern, value, .. } => {
                    let val_errs = self
                        .expr_value_errors(lookup_module_id, value, &temp_scopes)
                        .or_else(|| self.non_result_wildcard_enum_errors(value));
                    match &pattern.kind {
                        PatternKind::Ident(name) => temp_scopes.insert(name, val_errs),
                        _ => temp_scopes.bind_non_error_pattern(pattern),
                    }
                }
                StmtKind::Assign { target, value } => {
                    if let ExprKind::Ident(name) = &Self::unwrap_parens(target).kind {
                        if let Some(errs) = self
                            .expr_value_errors(lookup_module_id, value, &temp_scopes)
                            .or_else(|| self.non_result_wildcard_enum_errors(value))
                        {
                            temp_scopes.merge_assign(name, errs);
                        }
                    }
                }
                StmtKind::Expr(e) if is_last => {
                    result = self.expr_value_errors(lookup_module_id, e, &temp_scopes);
                }
                _ => {}
            }
        }
        result
    }

    fn resolve_callee(
        &self,
        lookup_module_id: &str,
        callee: &Expr,
        scopes: &ErrorScope,
    ) -> Option<ResolvedCallee<'a>> {
        let callee = Self::unwrap_parens(callee);
        match &callee.kind {
            ExprKind::Ident(name) => {
                if scopes.contains_local(name) {
                    return None;
                }
                if let Some((_, mod_name)) = lookup_module_id.rsplit_once("::") {
                    if let Some(mf) = self
                        .symbols()
                        .mod_fns
                        .get(&(mod_name.to_string(), name.clone()))
                    {
                        let canonical = self.lookup_canonical(&mf.module_id, &mf.name);
                        return Some(ResolvedCallee::Fn {
                            info: mf,
                            canonical,
                        });
                    }
                }
                if let Some(pf) = self
                    .symbols()
                    .private_fns
                    .get(&(lookup_module_id.to_string(), name.clone()))
                {
                    let canonical = self.lookup_canonical(&pf.module_id, &pf.name);
                    return Some(ResolvedCallee::Fn {
                        info: pf,
                        canonical,
                    });
                }
                self.symbols().fns.get(name).map(|f| {
                    let canonical = self.lookup_canonical(&f.module_id, &f.name);
                    ResolvedCallee::Fn { info: f, canonical }
                })
            }
            ExprKind::Field { base, field } => {
                let base_unwrapped = Self::unwrap_parens(base);
                if self.expr_ty(&base.span).is_none()
                    && self.expr_ty(&base_unwrapped.span).is_none()
                {
                    if let ExprKind::Ident(head) = &base_unwrapped.kind {
                        if scopes.contains_local(head) {
                            return None;
                        }
                        if let Some(op) = self.symbols().lookup_cap_op(head, field) {
                            return Some(ResolvedCallee::Fn {
                                info: op,
                                canonical: None,
                            });
                        }
                        if let Some(mf) = self.symbols().mod_fns.get(&(head.clone(), field.clone()))
                        {
                            let canonical = self.lookup_canonical(&mf.module_id, &mf.name);
                            return Some(ResolvedCallee::Fn {
                                info: mf,
                                canonical,
                            });
                        }
                        if self.symbols().structs.contains_key(head)
                            || self.symbols().enums.contains_key(head)
                            || PrimTy::from_name(head).is_some()
                        {
                            if let Some(m) = self.symbols().lookup_method(head, field) {
                                let canonical =
                                    self.lookup_canonical(&m.module_id, &format!("{head}.{field}"));
                                return Some(ResolvedCallee::Fn { info: m, canonical });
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
                    let canonical = self.lookup_canonical(&m.module_id, &format!("{head}.{field}"));
                    ResolvedCallee::Fn { info: m, canonical }
                })
            }
            _ => None,
        }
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
    use super::*;
    use faro_check::{check_workspace_detailed, SourceFile};

    fn infer_from_source(src: &str) -> HashMap<(String, String), BTreeSet<String>> {
        let checked = check_workspace_detailed(&[SourceFile {
            name: "test.faro".into(),
            content: src.into(),
        }]);
        assert!(
            checked.diagnostics.is_empty(),
            "unexpected diagnostics: {:#?}",
            checked.diagnostics
        );
        let typed = checked.typed.expect("type check output");
        infer_exact_errors(&checked.parsed, &typed)
    }

    fn set(items: &[&str]) -> BTreeSet<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn infers_direct_fail_variants_and_payloads() {
        let src = r#"
pub enum LedgerErr {
    Frozen,
    Insufficient(u64),
    Unused,
}

pub struct Account {
    pub balance: u64,
    pub frozen: bool,
}

pub fn debit(inout acc: Account, amount: u64) -> () ! LedgerErr {
    if acc.frozen {
        fail LedgerErr.Frozen
    }
    if acc.balance < amount {
        fail LedgerErr.Insufficient(amount - acc.balance)
    }
    acc.balance = acc.balance - amount
}
"#;
        let inferred = infer_from_source(src);
        assert_eq!(
            inferred.get(&("test.faro".into(), "debit".into())),
            Some(&set(&["LedgerErr.Frozen", "LedgerErr.Insufficient"]))
        );
    }

    #[test]
    fn propagates_transitive_subset_across_try_await_and_parens() {
        let src = r#"
pub enum E {
    A,
    B,
    C,
}

pub cap Io {
    fn tick(self) -> u64 uses [Async]
}

fn helper() -> u64 ! E {
    fail E.A
}

fn async_helper() -> u64 ! E {
    let _t = Io.tick().await
    fail E.B
}

pub fn caller_sync() -> u64 ! E {
    let x = (helper())?
    return x
}

pub fn caller_async() -> u64 ! E uses [Async, Io] {
    return async_helper().await?
}
"#;
        let inferred = infer_from_source(src);
        assert_eq!(
            inferred.get(&("test.faro".into(), "helper".into())),
            Some(&set(&["E.A"]))
        );
        assert_eq!(
            inferred.get(&("test.faro".into(), "caller_sync".into())),
            Some(&set(&["E.A"]))
        );
        assert_eq!(
            inferred.get(&("test.faro".into(), "caller_async".into())),
            Some(&set(&["E.B"]))
        );
    }

    #[test]
    fn narrows_match_err_arms_and_expands_opaque_cap_errors() {
        let src = r#"
pub enum DbErr {
    NotFound,
    Timeout,
}

pub enum ApiErr {
    UserNotFound,
    BadInput,
}

pub struct User {
    pub id: u64,
}

pub cap Db {
    fn find_user(self, id: u64) -> User ! DbErr uses [Async]
    fn insert_order(self, uid: u64) -> u64 ! DbErr uses [Async]
}

pub fn lookup(id: u64) -> User ! ApiErr | DbErr uses [Async, Db] {
    match Db.find_user(id).await {
        Ok(u) => return u,
        Err(DbErr.NotFound) => fail ApiErr.UserNotFound,
        Err(e) => fail e,
    }
}

pub fn insert_opaque(id: u64) -> u64 ! DbErr uses [Async, Db] {
    return Db.insert_order(id).await?
}
"#;
        let inferred = infer_from_source(src);
        assert_eq!(
            inferred.get(&("test.faro".into(), "lookup".into())),
            Some(&set(&["ApiErr.UserNotFound", "DbErr.Timeout"]))
        );
        assert_eq!(
            inferred.get(&("test.faro".into(), "insert_opaque".into())),
            Some(&set(&["DbErr.*"]))
        );
    }

    #[test]
    fn converges_on_mutually_recursive_functions() {
        let src = r#"
pub enum RecErr {
    Left,
    Right,
    NeverUsed,
}

pub fn ping(n: u64) -> u64 ! RecErr {
    if n == 0 {
        fail RecErr.Left
    }
    return pong(n - 1)?
}

pub fn pong(n: u64) -> u64 ! RecErr {
    if n == 0 {
        fail RecErr.Right
    }
    return ping(n - 1)?
}
"#;
        let inferred = infer_from_source(src);
        assert_eq!(
            inferred.get(&("test.faro".into(), "ping".into())),
            Some(&set(&["RecErr.Left", "RecErr.Right"]))
        );
        assert_eq!(
            inferred.get(&("test.faro".into(), "pong".into())),
            Some(&set(&["RecErr.Left", "RecErr.Right"]))
        );
    }

    #[test]
    fn does_not_leak_closure_fail_or_try_into_enclosing_fn() {
        let src = r#"
pub enum InnerErr {
    Boom,
}

fn may_boom() -> u64 ! InnerErr {
    fail InnerErr.Boom
}

pub fn make_cb() -> u64 {
    let _cb: fn() -> u64 ! InnerErr = || {
        if true {
            fail InnerErr.Boom
        }
        return may_boom()?
    }
    return 0
}

pub fn invoke_opaque_cb(cb: fn() -> u64 ! InnerErr) -> u64 ! InnerErr {
    return cb()?
}
"#;
        let inferred = infer_from_source(src);
        assert_eq!(
            inferred.get(&("test.faro".into(), "make_cb".into())),
            Some(&set(&[]))
        );
        assert_eq!(
            inferred.get(&("test.faro".into(), "invoke_opaque_cb".into())),
            Some(&set(&["InnerErr.*"]))
        );
    }

    #[test]
    fn tracks_local_error_var_try_and_let_shadowing() {
        let src = r#"
pub enum E {
    First,
    Second,
    Third,
}

fn helper() -> u64 ! E {
    fail E.First
}

pub fn try_local_var() -> u64 ! E {
    let r = helper()
    return r?
}

pub fn shadowed_local() -> () ! E {
    let e = E.First
    let e = E.Second
    fail e
}

pub fn param_fallback(e: E) -> () ! E {
    fail e
}
"#;
        let inferred = infer_from_source(src);
        assert_eq!(
            inferred.get(&("test.faro".into(), "try_local_var".into())),
            Some(&set(&["E.First"]))
        );
        assert_eq!(
            inferred.get(&("test.faro".into(), "shadowed_local".into())),
            Some(&set(&["E.Second"]))
        );
        assert_eq!(
            inferred.get(&("test.faro".into(), "param_fallback".into())),
            Some(&set(&["E.*"]))
        );
    }

    #[test]
    fn propagates_across_impl_methods_and_inline_mods() {
        let src = r#"
pub enum StoreErr {
    Empty,
    Full,
    Corrupt,
}

pub struct Bucket {
    pub count: u64,
}

impl Bucket {
    fn check_non_empty(self) -> () ! StoreErr {
        if self.count == 0 {
            fail StoreErr.Empty
        }
    }

    pub fn take_one(inout self) -> u64 ! StoreErr {
        self.check_non_empty()?
        self.count = self.count - 1
        return self.count
    }
}

pub mod inner {
    pub fn sub_fail() -> u64 ! StoreErr {
        fail StoreErr.Full
    }
}

pub fn use_mod_fn() -> u64 ! StoreErr {
    return inner.sub_fail()?
}
"#;
        let inferred = infer_from_source(src);
        assert_eq!(
            inferred.get(&("test.faro".into(), "Bucket.check_non_empty".into())),
            Some(&set(&["StoreErr.Empty"]))
        );
        assert_eq!(
            inferred.get(&("test.faro".into(), "Bucket.take_one".into())),
            Some(&set(&["StoreErr.Empty"]))
        );
        assert_eq!(
            inferred.get(&("test.faro".into(), "inner::sub_fail".into())),
            Some(&set(&["StoreErr.Full"]))
        );
        assert_eq!(
            inferred.get(&("test.faro".into(), "use_mod_fn".into())),
            Some(&set(&["StoreErr.Full"]))
        );
    }

    #[test]
    fn handles_while_with_block_shadowing_helper_narrowing_and_multifile() {
        let checked = check_workspace_detailed(&[
            SourceFile {
                name: "dep.faro".into(),
                content: r#"
pub enum AppErr {
    Alpha,
    Beta,
    Gamma,
}

pub cap Log {
    fn emit(self, code: u64)
}

pub struct NullLog {}
impl Log for NullLog {
    fn emit(self, code: u64) {}
}

impl AppErr {
    pub fn assoc_fail() -> u64 ! AppErr {
        fail AppErr.Gamma
    }
}

pub fn exact_alpha() -> u64 ! AppErr {
    fail AppErr.Alpha
}
"#
                .into(),
            },
            SourceFile {
                name: "main.faro".into(),
                content: r#"
pub enum WrapErr {
    Other,
}

pub fn narrowed_to_none() -> u64 ! AppErr | WrapErr {
    match exact_alpha() {
        Ok(v) => return v,
        Err(AppErr.Alpha) => fail WrapErr.Other,
        Err(e) => fail e,
    }
}

pub fn subexprs_and_shadowing(flag: bool) -> u64 ! AppErr {
    let e = AppErr.Alpha
    if flag {
        let e = AppErr.Beta
        let _x = {
            let logger = NullLog()
            with { Log: logger } {
                Log.emit(1)
                while false {
                    let _ = AppErr.assoc_fail()?
                }
            }
            0
        }
        fail e
    }
    fail e
}
"#
                .into(),
            },
        ]);
        assert!(
            checked.diagnostics.is_empty(),
            "unexpected diagnostics: {:#?}",
            checked.diagnostics
        );
        let typed = checked.typed.expect("type check output");
        let inferred = infer_exact_errors(&checked.parsed, &typed);

        assert_eq!(
            inferred.get(&("main.faro".into(), "narrowed_to_none".into())),
            Some(&set(&["WrapErr.Other"]))
        );
        assert_eq!(
            inferred.get(&("main.faro".into(), "subexprs_and_shadowing".into())),
            Some(&set(&["AppErr.Alpha", "AppErr.Beta", "AppErr.Gamma"]))
        );
        assert_eq!(
            inferred.get(&("dep.faro".into(), "AppErr.assoc_fail".into())),
            Some(&set(&["AppErr.Gamma"]))
        );
    }

    #[test]
    fn pure_helper_returning_error_enum_falls_back_and_narrows_in_match() {
        let src = r#"
pub enum DbErr {
    NotFound,
    Timeout,
    Denied,
}

fn make_err() -> DbErr {
    return DbErr.NotFound
}

pub fn fail_from_pure_helper() -> () ! DbErr {
    fail make_err()
}

pub fn match_from_pure_helper() -> () ! DbErr {
    match make_err() {
        DbErr.NotFound => return (),
        other => fail other,
    }
}
"#;
        let inferred = infer_from_source(src);
        assert_eq!(
            inferred.get(&("test.faro".into(), "fail_from_pure_helper".into())),
            Some(&set(&["DbErr.*"]))
        );
        assert_eq!(
            inferred.get(&("test.faro".into(), "match_from_pure_helper".into())),
            Some(&set(&["DbErr.Denied", "DbErr.Timeout"]))
        );
    }

    #[test]
    fn match_payload_narrowing_respects_irrefutable_vs_refutable_patterns() {
        let src = r#"
pub enum PayErr {
    Code(u64),
    Other,
}

pub cap Net {
    fn fetch(self) -> u64 ! PayErr
}

fn concrete_fetch(flag: bool) -> u64 ! PayErr {
    if flag {
        fail PayErr.Code(1)
    }
    fail PayErr.Other
}

pub fn irrefutable_payload_narrows() -> u64 ! PayErr uses [Net] {
    match Net.fetch() {
        Ok(v) => return v,
        Err(PayErr.Code(_)) => return 0,
        Err(e) => fail e,
    }
}

pub fn refutable_payload_does_not_narrow_opaque() -> u64 ! PayErr uses [Net] {
    match Net.fetch() {
        Ok(v) => return v,
        Err(PayErr.Code(0)) => return 0,
        Err(e) => fail e,
    }
}

pub fn refutable_payload_does_not_narrow_concrete(flag: bool) -> u64 ! PayErr {
    match concrete_fetch(flag) {
        Ok(v) => return v,
        Err(PayErr.Code(0)) => return 0,
        Err(e) => fail e,
    }
}
"#;
        let inferred = infer_from_source(src);
        assert_eq!(
            inferred.get(&("test.faro".into(), "irrefutable_payload_narrows".into())),
            Some(&set(&["PayErr.Other"]))
        );
        assert_eq!(
            inferred.get(&(
                "test.faro".into(),
                "refutable_payload_does_not_narrow_opaque".into()
            )),
            Some(&set(&["PayErr.*"]))
        );
        assert_eq!(
            inferred.get(&(
                "test.faro".into(),
                "refutable_payload_does_not_narrow_concrete".into()
            )),
            Some(&set(&["PayErr.Code", "PayErr.Other"]))
        );
    }

    #[test]
    fn distinguishes_concrete_cap_impl_method_from_cap_op_call() {
        let src = r#"
pub enum IoErr {
    DiskFull,
    PermissionDenied,
}

pub cap Storage {
    fn write(self, v: u64) -> () ! IoErr
}

pub struct DiskStore {}

impl Storage for DiskStore {
    fn write(self, v: u64) -> () ! IoErr {
        fail IoErr.DiskFull
    }
}

pub fn via_concrete_impl() -> () ! IoErr {
    let d = DiskStore()
    d.write(1)?
}

pub fn via_capability() -> () ! IoErr uses [Storage] {
    Storage.write(1)?
}
"#;
        let inferred = infer_from_source(src);
        assert_eq!(
            inferred.get(&("test.faro".into(), "Storage for DiskStore.write".into())),
            Some(&set(&["IoErr.DiskFull"]))
        );
        assert_eq!(
            inferred.get(&("test.faro".into(), "via_concrete_impl".into())),
            Some(&set(&["IoErr.DiskFull"]))
        );
        assert_eq!(
            inferred.get(&("test.faro".into(), "via_capability".into())),
            Some(&set(&["IoErr.*"]))
        );
    }

    #[test]
    fn disambiguates_inferred_errors_across_multiple_cap_impls_on_same_type() {
        let src = r#"
pub enum ErrA {
    One,
    UnusedA,
}

pub enum ErrB {
    Two,
    UnusedB,
}

pub cap CapA {
    fn op(self) -> u64 ! ErrA
}

pub cap CapB {
    fn op(self) -> u64 ! ErrB
}

pub cap CapC {
    fn op(self) -> u64
}

pub struct MultiImpl {}

impl CapA for MultiImpl {
    fn op(self) -> u64 ! ErrA {
        fail ErrA.One
    }
}

impl CapB for MultiImpl {
    fn op(self) -> u64 ! ErrB {
        fail ErrB.Two
    }
}

impl CapC for MultiImpl {
    fn op(self) -> u64 {
        return 42
    }
}
"#;
        let inferred = infer_from_source(src);
        assert_eq!(
            inferred.get(&("test.faro".into(), "CapA for MultiImpl.op".into())),
            Some(&set(&["ErrA.One"]))
        );
        assert_eq!(
            inferred.get(&("test.faro".into(), "CapB for MultiImpl.op".into())),
            Some(&set(&["ErrB.Two"]))
        );
        assert_eq!(
            inferred.get(&("test.faro".into(), "CapC for MultiImpl.op".into())),
            Some(&set(&[]))
        );
    }

    #[test]
    fn preserves_enum_wildcard_when_untracked_values_mix_in_if_match_and_assign() {
        let src = r#"
pub enum DbErr {
    NotFound,
    Timeout,
    Denied,
}

fn make_err() -> DbErr {
    return DbErr.Timeout
}

pub fn if_mix_make_err(cond: bool) -> u64 ! DbErr {
    let e = if cond {
        DbErr.NotFound
    } else {
        make_err()
    }
    fail e
}

pub fn if_mix_param_err(cond: bool, param_err: DbErr) -> u64 ! DbErr {
    let e = if cond {
        param_err
    } else {
        DbErr.NotFound
    }
    fail e
}

pub fn if_diverging_else_keeps_exact_variant(cond: bool) -> u64 ! DbErr {
    let e = if cond {
        DbErr.NotFound
    } else {
        return 0
    }
    fail e
}

pub fn match_mix_untracked(flag: bool, param_err: DbErr) -> u64 ! DbErr {
    let e = match flag {
        true => DbErr.NotFound,
        false => make_err(),
    }
    let e2 = match flag {
        true => param_err,
        false => DbErr.NotFound,
    }
    if flag {
        fail e
    }
    fail e2
}

pub fn assign_mix_untracked(param_err: DbErr) -> u64 ! DbErr {
    let mut e = DbErr.NotFound
    e = make_err()
    if true {
        fail e
    }
    let mut e2 = param_err
    e2 = DbErr.NotFound
    fail e2
}

pub fn block_tail_assign_mix_untracked() -> u64 ! DbErr {
    let e = {
        let mut x = DbErr.NotFound
        x = make_err()
        x
    }
    fail e
}
"#;
        let inferred = infer_from_source(src);
        let if_make = inferred
            .get(&("test.faro".into(), "if_mix_make_err".into()))
            .expect("if_mix_make_err");
        assert!(if_make.contains("DbErr.*"), "{if_make:?}");

        let if_param = inferred
            .get(&("test.faro".into(), "if_mix_param_err".into()))
            .expect("if_mix_param_err");
        assert!(if_param.contains("DbErr.*"), "{if_param:?}");

        assert_eq!(
            inferred.get(&(
                "test.faro".into(),
                "if_diverging_else_keeps_exact_variant".into()
            )),
            Some(&set(&["DbErr.NotFound"]))
        );

        let match_mix = inferred
            .get(&("test.faro".into(), "match_mix_untracked".into()))
            .expect("match_mix_untracked");
        assert!(match_mix.contains("DbErr.*"), "{match_mix:?}");

        let assign_mix = inferred
            .get(&("test.faro".into(), "assign_mix_untracked".into()))
            .expect("assign_mix_untracked");
        assert!(assign_mix.contains("DbErr.*"), "{assign_mix:?}");

        let block_assign = inferred
            .get(&("test.faro".into(), "block_tail_assign_mix_untracked".into()))
            .expect("block_tail_assign_mix_untracked");
        assert!(block_assign.contains("DbErr.*"), "{block_assign:?}");
    }
}

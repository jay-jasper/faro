use crate::errors::infer_exact_errors;
use crate::model::*;
use faro_check::caps::CapAnalysis;
use faro_check::CheckedWorkspace;
use faro_diag::Span;
use faro_syntax::ast::*;
use faro_types::symbols::{type_head_name, SymbolTable};
use faro_types::ty::{Ty, TypeProperties};
use faro_types::value_form::classify_ty;
use faro_types::TypeCheckOutput;
use std::collections::{BTreeSet, HashMap};

/// Extract all seven §3.6 audit sections from a checked workspace.
pub fn extract_audit(checked: &CheckedWorkspace, elapsed_ms: u64) -> AuditReport {
    let (Some(typed), Some(cap_analysis)) = (&checked.typed, &checked.cap_analysis) else {
        return AuditReport {
            ok: false,
            elapsed_ms,
            diagnostics: checked.diagnostics.clone(),
            modules: Vec::new(),
        };
    };
    if !checked.diagnostics.is_empty() {
        return AuditReport {
            ok: false,
            elapsed_ms,
            diagnostics: checked.diagnostics.clone(),
            modules: Vec::new(),
        };
    }

    let sources: HashMap<&str, &str> = checked
        .files
        .iter()
        .map(|sf| (sf.name.as_str(), sf.content.as_str()))
        .collect();
    let exact_errors = infer_exact_errors(&checked.parsed, typed);
    let cap_impl_index = build_cap_impl_digested_index(typed);
    let custom_discard_spans = build_custom_discard_spans(checked);

    let ctx = ExtractCtx {
        sources: &sources,
        typed,
        cap_analysis,
        exact_errors: &exact_errors,
        inferred_private_uses: &checked.inferred_private_uses,
        cap_impl_index: &cap_impl_index,
        custom_discard_spans: &custom_discard_spans,
    };

    let modules = checked
        .parsed
        .iter()
        .map(|(module_id, file)| ctx.extract_module(module_id, file))
        .collect();

    AuditReport {
        ok: true,
        elapsed_ms,
        diagnostics: Vec::new(),
        modules,
    }
}

struct ExtractCtx<'a> {
    sources: &'a HashMap<&'a str, &'a str>,
    typed: &'a TypeCheckOutput,
    cap_analysis: &'a CapAnalysis,
    exact_errors: &'a HashMap<(String, String), BTreeSet<String>>,
    inferred_private_uses: &'a HashMap<(String, String), BTreeSet<String>>,
    cap_impl_index: &'a HashMap<(String, String), BTreeSet<String>>,
    custom_discard_spans: &'a HashMap<String, Span>,
}

impl<'a> ExtractCtx<'a> {
    fn extract_module(&self, module_id: &str, file: &File) -> ModuleAudit {
        let mut out = ModuleAudit {
            module: module_id.to_string(),
            types: Vec::new(),
            pub_fns: Vec::new(),
            private_fns: Vec::new(),
            cap_bindings: Vec::new(),
            unsafe_items: Vec::new(),
            unique_discards: Vec::new(),
        };
        self.extract_items(module_id, None, true, &file.items, &mut out);
        out
    }

    fn extract_items(
        &self,
        file_module_id: &str,
        mod_prefix: Option<&str>,
        in_pub_mod: bool,
        items: &[Item],
        out: &mut ModuleAudit,
    ) {
        let cap_module_id = match mod_prefix {
            Some(prefix) => format!("{file_module_id}::{prefix}"),
            None => file_module_id.to_string(),
        };

        for item in items {
            match &item.kind {
                ItemKind::Struct(s) => {
                    if item.is_pub && in_pub_mod {
                        out.types
                            .push(self.extract_struct_type(item, s, mod_prefix));
                    }
                    if s.modifier == StructMod::Unique {
                        out.unique_discards
                            .push(self.extract_unique_discard(&item.span, s, mod_prefix));
                    }
                }
                ItemKind::Enum(e) => {
                    if item.is_pub && in_pub_mod {
                        out.types.push(self.extract_enum_type(item, e, mod_prefix));
                    }
                }
                ItemKind::TypeAlias(ta) => {
                    if item.is_pub && in_pub_mod {
                        out.types
                            .push(self.extract_type_alias(item, ta, mod_prefix));
                    }
                }
                ItemKind::Static(s) => {
                    if s.is_mut {
                        out.unsafe_items.push(UnsafeItemAudit {
                            kind: UnsafeKind::StaticMut,
                            enclosing_fn: None,
                            detail: format!(
                                "static mut {}: {}",
                                s.name,
                                format_type_expr(self.sources, &s.ty)
                            ),
                            span: item.span.clone(),
                        });
                    }
                }
                ItemKind::Extern(ext) => {
                    let abi = ext.abi.trim_matches('"');
                    let sig_names: Vec<String> =
                        ext.sigs.iter().map(|s| format!("fn {}", s.name)).collect();
                    out.unsafe_items.push(UnsafeItemAudit {
                        kind: UnsafeKind::ExternDecl,
                        enclosing_fn: None,
                        detail: format!("extern \"{abi}\" {{ {} }}", sig_names.join(", ")),
                        span: ext.span.clone(),
                    });
                }
                ItemKind::Fn(f) => {
                    let fn_key = qualified_name(mod_prefix, &f.sig.name);
                    let has_unsafe = block_has_unsafe(&f.body);
                    let mut locals = LocalScopes::from_fn_params(&f.sig.params);
                    let scope = ScanScope {
                        cap_module_id: &cap_module_id,
                        enclosing_fn: &fn_key,
                    };
                    self.scan_block(
                        scope,
                        &f.body,
                        &mut locals,
                        &mut out.cap_bindings,
                        &mut out.unsafe_items,
                    );

                    if item.is_pub {
                        let fn_audit = self.build_pub_fn_audit(
                            file_module_id,
                            &cap_module_id,
                            &f.sig.name,
                            &fn_key,
                            mod_prefix.map(str::to_string),
                            None,
                            &[],
                            true,
                            &[],
                            &item.attrs,
                            f,
                            &item.span,
                            has_unsafe,
                        );
                        out.pub_fns.push(fn_audit);
                    } else {
                        let inferred_uses = self
                            .inferred_private_uses
                            .get(&(cap_module_id.clone(), f.sig.name.clone()))
                            .or_else(|| {
                                self.cap_analysis
                                    .fn_available_caps
                                    .get(&(cap_module_id.clone(), f.sig.name.clone()))
                            })
                            .cloned()
                            .unwrap_or_default();
                        let alloc = inferred_uses.contains("Alloc");
                        let suspends = inferred_uses.contains("Async");
                        out.private_fns.push(PrivateFnAudit {
                            name: f.sig.name.clone(),
                            owner: mod_prefix.map(str::to_string),
                            inferred_uses,
                            alloc,
                            suspends,
                            has_unsafe,
                            span: item.span.clone(),
                        });
                    }
                }
                ItemKind::Impl(imp) => {
                    let recv_name = impl_receiver_name(imp);
                    let impl_uses: Vec<String> =
                        imp.uses.iter().map(|p| p.segments.join(".")).collect();
                    let impl_trait = imp
                        .for_type
                        .as_ref()
                        .map(|_| type_expr_head_name(&imp.target_or_trait));
                    let is_trait_or_cap_impl = impl_trait.is_some();

                    for m in &imp.methods {
                        let raw_key = format!("{recv_name}.{}", m.func.sig.name);
                        let fn_key = qualified_name(mod_prefix, &raw_key);
                        let error_raw_key = match &impl_trait {
                            Some(tr) => format!("{tr} for {raw_key}"),
                            None => raw_key.clone(),
                        };
                        let error_fn_key = qualified_name(mod_prefix, &error_raw_key);
                        let has_unsafe = block_has_unsafe(&m.func.body);
                        let mut locals = LocalScopes::from_fn_params(&m.func.sig.params);
                        let scope = ScanScope {
                            cap_module_id: &cap_module_id,
                            enclosing_fn: &fn_key,
                        };
                        self.scan_block(
                            scope,
                            &m.func.body,
                            &mut locals,
                            &mut out.cap_bindings,
                            &mut out.unsafe_items,
                        );

                        if m.is_pub || is_trait_or_cap_impl {
                            let fn_audit = self.build_pub_fn_audit(
                                file_module_id,
                                &cap_module_id,
                                &raw_key,
                                &error_fn_key,
                                Some(recv_name.clone()),
                                impl_trait.clone(),
                                &imp.generics,
                                m.is_pub || is_trait_or_cap_impl,
                                &impl_uses,
                                &m.attrs,
                                &m.func,
                                &m.func.span,
                                has_unsafe,
                            );
                            out.pub_fns.push(fn_audit);
                        } else {
                            let inferred_uses = self
                                .inferred_private_uses
                                .get(&(cap_module_id.clone(), raw_key.clone()))
                                .or_else(|| {
                                    self.cap_analysis
                                        .fn_available_caps
                                        .get(&(cap_module_id.clone(), raw_key.clone()))
                                })
                                .cloned()
                                .unwrap_or_default();
                            let alloc = inferred_uses.contains("Alloc");
                            let suspends = inferred_uses.contains("Async");
                            out.private_fns.push(PrivateFnAudit {
                                name: m.func.sig.name.clone(),
                                owner: Some(recv_name.clone()),
                                inferred_uses,
                                alloc,
                                suspends,
                                has_unsafe,
                                span: m.func.span.clone(),
                            });
                        }
                    }
                }
                ItemKind::Mod(m) => {
                    if let Some(sub_items) = &m.items {
                        let next_prefix = qualified_name(mod_prefix, &m.name);
                        self.extract_items(
                            file_module_id,
                            Some(&next_prefix),
                            in_pub_mod && item.is_pub,
                            sub_items,
                            out,
                        );
                    }
                }
                ItemKind::Trait(_)
                | ItemKind::Cap(_)
                | ItemKind::Const(_)
                | ItemKind::Use(_)
                | ItemKind::Comptime(_) => {}
            }
        }
    }

    fn type_props_for(&self, name: &str) -> TypeProperties {
        self.typed.type_props.get(name).copied().unwrap_or_else(|| {
            classify_ty(
                &Ty::Named {
                    name: name.to_string(),
                    args: Vec::new(),
                },
                &self.typed.symbols,
            )
        })
    }

    fn extract_struct_type(
        &self,
        item: &Item,
        s: &StructDecl,
        mod_prefix: Option<&str>,
    ) -> TypeAudit {
        let kind = match s.modifier {
            StructMod::None => TypeKind::Struct,
            StructMod::View => TypeKind::ViewStruct,
            StructMod::Unique => TypeKind::UniqueStruct,
        };
        let props = self.type_props_for(&s.name);
        let mut fields = Vec::new();
        let mut invariants = Vec::new();
        for member in &s.members {
            match member {
                StructMember::Field(f) => {
                    fields.push(FieldAudit {
                        is_pub: f.is_pub,
                        name: f.name.clone(),
                        ty: format_type_expr(self.sources, &f.ty),
                        cross_module_readonly: f.is_pub,
                        span: f.span.clone(),
                    });
                }
                StructMember::Invariant(expr, _) => {
                    invariants.push(expr_snippet(self.sources, expr));
                }
            }
        }
        TypeAudit {
            doc: extract_doc_comment(self.sources, &item.span, &item.attrs),
            kind,
            name: qualified_name(mod_prefix, &s.name),
            generics: format_generics(self.sources, &s.generics),
            value_form: props.form,
            sendable: props.sendable,
            fields,
            variants: Vec::new(),
            invariants,
            alias_target: None,
            span: item.span.clone(),
        }
    }

    fn extract_enum_type(&self, item: &Item, e: &EnumDecl, mod_prefix: Option<&str>) -> TypeAudit {
        let props = self.type_props_for(&e.name);
        let variants = e
            .variants
            .iter()
            .map(|v| VariantAudit {
                name: v.name.clone(),
                payload: v
                    .payload
                    .iter()
                    .map(|t| format_type_expr(self.sources, t))
                    .collect(),
                span: v.span.clone(),
            })
            .collect();
        TypeAudit {
            doc: extract_doc_comment(self.sources, &item.span, &item.attrs),
            kind: TypeKind::Enum,
            name: qualified_name(mod_prefix, &e.name),
            generics: format_generics(self.sources, &e.generics),
            value_form: props.form,
            sendable: props.sendable,
            fields: Vec::new(),
            variants,
            invariants: Vec::new(),
            alias_target: None,
            span: item.span.clone(),
        }
    }

    fn extract_type_alias(
        &self,
        item: &Item,
        ta: &TypeAliasDecl,
        mod_prefix: Option<&str>,
    ) -> TypeAudit {
        let props = if let Some(info) = self.typed.symbols.type_aliases.get(&ta.name) {
            classify_ty(&info.ty, &self.typed.symbols)
        } else {
            let mut tmp_diags = Vec::new();
            let tps = extract_type_param_names(&ta.generics);
            let resolved = self
                .typed
                .symbols
                .resolve_type_expr(&ta.ty, &tps, &mut tmp_diags);
            classify_ty(&resolved, &self.typed.symbols)
        };
        TypeAudit {
            doc: extract_doc_comment(self.sources, &item.span, &item.attrs),
            kind: TypeKind::TypeAlias,
            name: qualified_name(mod_prefix, &ta.name),
            generics: format_generics(self.sources, &ta.generics),
            value_form: props.form,
            sendable: props.sendable,
            fields: Vec::new(),
            variants: Vec::new(),
            invariants: Vec::new(),
            alias_target: Some(format_type_expr(self.sources, &ta.ty)),
            span: item.span.clone(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn build_pub_fn_audit(
        &self,
        file_module_id: &str,
        cap_module_id: &str,
        cap_fn_key: &str,
        error_fn_key: &str,
        owner: Option<String>,
        impl_trait: Option<String>,
        impl_generics: &[GenericParam],
        is_pub: bool,
        impl_uses: &[String],
        attrs: &[Attr],
        f: &FnDecl,
        span: &Span,
        has_unsafe: bool,
    ) -> FnAudit {
        let params = f
            .sig
            .params
            .iter()
            .map(|p| match p {
                Param::SelfParam { mode, .. } => ParamAudit {
                    mode: *mode,
                    name: "self".to_string(),
                    ty: "Self".to_string(),
                    is_self: true,
                },
                Param::Named { mode, name, ty, .. } => ParamAudit {
                    mode: *mode,
                    name: name.clone(),
                    ty: format_type_expr(self.sources, ty),
                    is_self: false,
                },
            })
            .collect();

        let ret_ty = match &f.sig.ret {
            Some(r) => format_type_expr(self.sources, &r.ty),
            None => "()".to_string(),
        };
        let declared_errors: BTreeSet<String> = f
            .sig
            .ret
            .as_ref()
            .map(|r| r.errors.iter().map(|e| e.segments.join(".")).collect())
            .unwrap_or_default();
        let inferred_errors = self
            .exact_errors
            .get(&(file_module_id.to_string(), error_fn_key.to_string()))
            .cloned()
            .unwrap_or_default();

        let declared_uses: Vec<String> = f.sig.uses.iter().map(|p| p.segments.join(".")).collect();
        let mut expanded_uses = expand_cap_names(&self.typed.symbols, &declared_uses);
        expanded_uses.extend(expand_cap_names(&self.typed.symbols, impl_uses));
        if attrs.iter().any(|a| a.name == "test") && !f.sig.has_uses_clause {
            if let Some(avail) = self
                .cap_analysis
                .fn_available_caps
                .get(&(cap_module_id.to_string(), cap_fn_key.to_string()))
            {
                expanded_uses.extend(avail.iter().cloned());
            }
        }

        let alloc = expanded_uses.contains("Alloc");
        let suspends = expanded_uses.contains("Async");

        let contract = f.contract.as_ref().map(|c| {
            let mut requires = Vec::new();
            let mut ensures = Vec::new();
            let mut onfails = Vec::new();
            for clause in &c.clauses {
                match clause {
                    ContractClause::Require(expr, _) => {
                        requires.push(expr_snippet(self.sources, expr));
                    }
                    ContractClause::Ensure(expr, _) => {
                        ensures.push(expr_snippet(self.sources, expr));
                    }
                    ContractClause::Onfail(expr, _) => {
                        onfails.push(expr_snippet(self.sources, expr));
                    }
                }
            }
            ContractAudit {
                requires,
                ensures,
                onfails,
                span: c.span.clone(),
            }
        });

        let tier3_status = if attrs.iter().any(|a| a.name == "verify") {
            "enabled (@verify)".to_string()
        } else {
            "not_enabled".to_string()
        };

        FnAudit {
            doc: extract_doc_comment(self.sources, span, attrs),
            name: f.sig.name.clone(),
            owner,
            impl_trait,
            generics: format_fn_generics(self.sources, impl_generics, &f.sig.generics),
            is_pub,
            params,
            ret_ty,
            declared_errors,
            inferred_errors,
            declared_uses,
            expanded_uses,
            alloc,
            suspends,
            has_unsafe,
            contract,
            verification: VerificationStatus {
                tier2_passed: None,
                kill_rate_pct: None,
                tier3_status,
            },
            span: span.clone(),
        }
    }

    fn extract_unique_discard(
        &self,
        item_span: &Span,
        s: &StructDecl,
        mod_prefix: Option<&str>,
    ) -> UniqueDiscardAudit {
        let display_name = qualified_name(mod_prefix, &s.name);
        if let Some(discard_fn) = self.typed.symbols.lookup_method(&s.name, "discard") {
            let key = (discard_fn.module_id.clone(), format!("{}.discard", s.name));
            let discard_caps = if let Some(avail) = self.cap_analysis.fn_available_caps.get(&key) {
                avail.clone()
            } else {
                expand_cap_names(&self.typed.symbols, &discard_fn.uses)
            };
            let span = self
                .custom_discard_spans
                .get(&s.name)
                .cloned()
                .unwrap_or_else(|| discard_fn.span.clone());
            return UniqueDiscardAudit {
                type_name: display_name,
                custom_discard: true,
                discard_caps,
                drop_order: Vec::new(),
                span,
            };
        }

        let drop_order: Vec<String> = s
            .members
            .iter()
            .filter_map(|m| match m {
                StructMember::Field(f) => Some(f.name.clone()),
                StructMember::Invariant(_, _) => None,
            })
            .rev()
            .collect();

        let mut discard_caps = BTreeSet::new();
        let mut visiting = BTreeSet::new();
        let struct_ty = if let Some(sinfo) = self.typed.symbols.structs.get(&s.name) {
            Ty::Named {
                name: s.name.clone(),
                args: sinfo
                    .type_params
                    .iter()
                    .map(|tp| Ty::TypeParam(tp.clone()))
                    .collect(),
            }
        } else {
            Ty::Named {
                name: s.name.clone(),
                args: Vec::new(),
            }
        };
        collect_discard_caps_for_ty(
            &struct_ty,
            &self.typed.symbols,
            self.cap_analysis,
            &mut visiting,
            &mut discard_caps,
        );

        UniqueDiscardAudit {
            type_name: display_name,
            custom_discard: false,
            discard_caps,
            drop_order,
            span: item_span.clone(),
        }
    }

    fn scan_block(
        &self,
        scope: ScanScope<'_>,
        block: &Block,
        locals: &mut LocalScopes,
        cap_bindings: &mut Vec<CapBindingAudit>,
        unsafe_items: &mut Vec<UnsafeItemAudit>,
    ) {
        locals.push();
        for stmt in &block.stmts {
            self.scan_stmt(scope, stmt, locals, cap_bindings, unsafe_items);
        }
        locals.pop();
    }

    fn scan_stmt(
        &self,
        scope: ScanScope<'_>,
        stmt: &Stmt,
        locals: &mut LocalScopes,
        cap_bindings: &mut Vec<CapBindingAudit>,
        unsafe_items: &mut Vec<UnsafeItemAudit>,
    ) {
        match &stmt.kind {
            StmtKind::Let { pattern, value, .. } => {
                self.scan_expr(scope, value, locals, cap_bindings, unsafe_items);
                locals.bind_pattern(pattern);
            }
            StmtKind::Return(Some(e)) | StmtKind::Fail(e) | StmtKind::Expr(e) => {
                self.scan_expr(scope, e, locals, cap_bindings, unsafe_items);
            }
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            StmtKind::While { cond, body, .. } => {
                self.scan_expr(scope, cond, locals, cap_bindings, unsafe_items);
                self.scan_block(scope, body, locals, cap_bindings, unsafe_items);
            }
            StmtKind::For {
                pattern,
                iter,
                body,
                ..
            } => {
                self.scan_expr(scope, iter, locals, cap_bindings, unsafe_items);
                locals.push();
                locals.bind_pattern(pattern);
                self.scan_block(scope, body, locals, cap_bindings, unsafe_items);
                locals.pop();
            }
            StmtKind::With { bindings, body } => {
                for b in bindings {
                    self.scan_expr(scope, &b.value, locals, cap_bindings, unsafe_items);
                    let val_ty = self
                        .expr_ty(&b.value.span)
                        .or_else(|| self.expr_ty(&unwrap_parens(&b.value).span));
                    let impl_ty = val_ty
                        .map(Ty::display)
                        .unwrap_or_else(|| expr_snippet(self.sources, &b.value));
                    let mut digested_caps = BTreeSet::new();
                    if let Some(type_name) = val_ty.and_then(type_head_name) {
                        if let Some(caps) =
                            self.cap_impl_index.get(&(b.cap_name.clone(), type_name))
                        {
                            digested_caps.extend(caps.iter().cloned());
                        }
                    }
                    digested_caps.remove(&b.cap_name);
                    cap_bindings.push(CapBindingAudit {
                        enclosing_fn: scope.enclosing_fn.to_string(),
                        cap_name: b.cap_name.clone(),
                        impl_ty,
                        is_inout: b.is_inout,
                        digested_caps,
                        span: b.span.clone(),
                    });
                }
                self.scan_block(scope, body, locals, cap_bindings, unsafe_items);
            }
            StmtKind::Assign { target, value } => {
                self.scan_expr(scope, target, locals, cap_bindings, unsafe_items);
                self.scan_expr(scope, value, locals, cap_bindings, unsafe_items);
            }
        }
    }

    fn scan_expr(
        &self,
        scope: ScanScope<'_>,
        expr: &Expr,
        locals: &mut LocalScopes,
        cap_bindings: &mut Vec<CapBindingAudit>,
        unsafe_items: &mut Vec<UnsafeItemAudit>,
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
                    self.scan_expr(scope, e, locals, cap_bindings, unsafe_items);
                }
            }
            ExprKind::ArrayRepeat { elem, count } => {
                self.scan_expr(scope, elem, locals, cap_bindings, unsafe_items);
                self.scan_expr(scope, count, locals, cap_bindings, unsafe_items);
            }
            ExprKind::Unary { expr: inner, .. }
            | ExprKind::Field { base: inner, .. }
            | ExprKind::Await(inner)
            | ExprKind::Try(inner) => {
                self.scan_expr(scope, inner, locals, cap_bindings, unsafe_items);
            }
            ExprKind::Binary { lhs, rhs, .. }
            | ExprKind::Index {
                base: lhs,
                index: rhs,
            } => {
                self.scan_expr(scope, lhs, locals, cap_bindings, unsafe_items);
                self.scan_expr(scope, rhs, locals, cap_bindings, unsafe_items);
            }
            ExprKind::Call { callee, args } => {
                let callee_unwrapped = unwrap_parens(callee);
                match &callee_unwrapped.kind {
                    ExprKind::Field { base, field } => {
                        let base_unwrapped = unwrap_parens(base);
                        if self.expr_ty(&base.span).is_none()
                            && self.expr_ty(&base_unwrapped.span).is_none()
                        {
                            if let ExprKind::Ident(head) = &base_unwrapped.kind {
                                if head == "Hardware" && !locals.contains(head) {
                                    let arg_snippet = args
                                        .first()
                                        .map(|a| expr_snippet(self.sources, &a.value))
                                        .unwrap_or_default();
                                    if field == "map" {
                                        unsafe_items.push(UnsafeItemAudit {
                                            kind: UnsafeKind::HardwareMap,
                                            enclosing_fn: Some(scope.enclosing_fn.to_string()),
                                            detail: format!("Hardware.map({arg_snippet})"),
                                            span: expr.span.clone(),
                                        });
                                    } else if field == "asm" {
                                        unsafe_items.push(UnsafeItemAudit {
                                            kind: UnsafeKind::HardwareAsm,
                                            enclosing_fn: Some(scope.enclosing_fn.to_string()),
                                            detail: format!("Hardware.asm({arg_snippet})"),
                                            span: expr.span.clone(),
                                        });
                                    }
                                }
                            }
                        }
                    }
                    ExprKind::Ident(name) => {
                        if let Some(extern_name) =
                            self.resolve_extern_callee(scope.cap_module_id, name, locals)
                        {
                            unsafe_items.push(UnsafeItemAudit {
                                kind: UnsafeKind::ExternCall,
                                enclosing_fn: Some(scope.enclosing_fn.to_string()),
                                detail: extern_name,
                                span: expr.span.clone(),
                            });
                        }
                    }
                    _ => {}
                }
                self.scan_expr(scope, callee, locals, cap_bindings, unsafe_items);
                for a in args {
                    self.scan_expr(scope, &a.value, locals, cap_bindings, unsafe_items);
                }
            }
            ExprKind::Closure { params, body } => {
                locals.push();
                for p in params {
                    locals.insert(&p.name);
                }
                self.scan_expr(scope, body, locals, cap_bindings, unsafe_items);
                locals.pop();
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                self.scan_expr(scope, cond, locals, cap_bindings, unsafe_items);
                self.scan_block(scope, then_block, locals, cap_bindings, unsafe_items);
                if let Some(eb) = else_branch {
                    self.scan_expr(scope, eb, locals, cap_bindings, unsafe_items);
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.scan_expr(scope, scrutinee, locals, cap_bindings, unsafe_items);
                for arm in arms {
                    locals.push();
                    locals.bind_pattern(&arm.pattern);
                    match &arm.body {
                        ArmBody::Expr(e) | ArmBody::Fail(e) | ArmBody::Return(Some(e)) => {
                            self.scan_expr(scope, e, locals, cap_bindings, unsafe_items);
                        }
                        ArmBody::Return(None) | ArmBody::Break | ArmBody::Continue => {}
                    }
                    locals.pop();
                }
            }
            ExprKind::Unsafe(b) => {
                unsafe_items.push(UnsafeItemAudit {
                    kind: UnsafeKind::UnsafeBlock,
                    enclosing_fn: Some(scope.enclosing_fn.to_string()),
                    detail: "unsafe { ... }".to_string(),
                    span: expr.span.clone(),
                });
                self.scan_block(scope, b, locals, cap_bindings, unsafe_items);
            }
            ExprKind::Comptime(b) | ExprKind::Block(b) => {
                self.scan_block(scope, b, locals, cap_bindings, unsafe_items);
            }
        }
    }

    fn resolve_extern_callee(
        &self,
        cap_module_id: &str,
        name: &str,
        locals: &LocalScopes,
    ) -> Option<String> {
        if locals.contains(name) {
            return None;
        }
        if let Some((_, mod_name)) = cap_module_id.rsplit_once("::") {
            if self
                .typed
                .symbols
                .mod_fns
                .contains_key(&(mod_name.to_string(), name.to_string()))
            {
                return None;
            }
        }
        if self
            .typed
            .symbols
            .private_fns
            .contains_key(&(cap_module_id.to_string(), name.to_string()))
        {
            return None;
        }
        if self.typed.symbols.statics.contains_key(name)
            || self.typed.symbols.consts.contains_key(name)
        {
            return None;
        }
        let finfo = self.typed.symbols.fns.get(name)?;
        if finfo.is_extern {
            Some(finfo.name.clone())
        } else {
            None
        }
    }

    fn expr_ty(&self, span: &Span) -> Option<&'a Ty> {
        self.typed
            .expr_types
            .get(&(span.file.clone(), span.start, span.end))
    }
}

#[derive(Clone, Copy)]
struct ScanScope<'a> {
    cap_module_id: &'a str,
    enclosing_fn: &'a str,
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
                if name != "_" && name != "None" {
                    s.insert(name.clone());
                }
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
                for elem in elems {
                    self.bind_pattern(elem);
                }
            }
            _ => {}
        }
    }

    fn contains(&self, name: &str) -> bool {
        self.scopes.iter().rev().any(|s| s.contains(name))
    }
}

fn build_cap_impl_digested_index(
    typed: &TypeCheckOutput,
) -> HashMap<(String, String), BTreeSet<String>> {
    let mut index: HashMap<(String, String), BTreeSet<String>> = HashMap::new();

    for imp in &typed.symbols.impls {
        if let Some(ref for_ty) = imp.for_type {
            let mut caps = expand_cap_names(&typed.symbols, &imp.uses);
            caps.remove(&imp.target_or_trait);
            index
                .entry((imp.target_or_trait.clone(), for_ty.clone()))
                .or_default()
                .extend(caps);
        }
    }

    index
}

fn build_custom_discard_spans(checked: &CheckedWorkspace) -> HashMap<String, Span> {
    let mut spans = HashMap::new();
    for (_, file) in &checked.parsed {
        collect_discard_spans_in_items(&file.items, &mut spans);
    }
    spans
}

fn collect_discard_spans_in_items(items: &[Item], spans: &mut HashMap<String, Span>) {
    for item in items {
        match &item.kind {
            ItemKind::Impl(imp) => {
                if imp.for_type.is_none() {
                    let recv = impl_receiver_name(imp);
                    for m in &imp.methods {
                        if m.func.sig.name == "discard" {
                            spans.insert(recv.clone(), m.func.span.clone());
                        }
                    }
                }
            }
            ItemKind::Mod(m) => {
                if let Some(sub_items) = &m.items {
                    collect_discard_spans_in_items(sub_items, spans);
                }
            }
            _ => {}
        }
    }
}

fn collect_discard_caps_for_ty(
    ty: &Ty,
    symbols: &SymbolTable,
    cap_analysis: &CapAnalysis,
    visiting: &mut BTreeSet<String>,
    out: &mut BTreeSet<String>,
) {
    if let Some(head) = type_head_name(ty) {
        if let Some(discard_fn) = symbols.lookup_method(&head, "discard") {
            let key = (discard_fn.module_id.clone(), format!("{head}.discard"));
            if let Some(avail) = cap_analysis.fn_available_caps.get(&key) {
                out.extend(avail.iter().cloned());
            } else {
                out.extend(expand_cap_names(symbols, &discard_fn.uses));
            }
            return;
        }
    }
    match ty {
        Ty::Tuple(elems) => {
            for e in elems.iter().rev() {
                collect_discard_caps_for_ty(e, symbols, cap_analysis, visiting, out);
            }
        }
        Ty::Array(elem, _) => {
            collect_discard_caps_for_ty(elem, symbols, cap_analysis, visiting, out);
        }
        Ty::Named { name, args } => {
            if !visiting.insert(name.clone()) {
                return;
            }
            if let Some(sinfo) = symbols.structs.get(name) {
                let mut map = HashMap::<String, Ty>::new();
                for (tp, ta) in sinfo.type_params.iter().zip(args.iter()) {
                    map.insert(tp.clone(), ta.clone());
                }
                for f in sinfo.fields.iter().rev() {
                    let fty = f.ty.subst(&map);
                    collect_discard_caps_for_ty(&fty, symbols, cap_analysis, visiting, out);
                }
            } else if let Some(einfo) = symbols.enums.get(name) {
                let mut map = HashMap::<String, Ty>::new();
                for (tp, ta) in einfo.type_params.iter().zip(args.iter()) {
                    map.insert(tp.clone(), ta.clone());
                }
                for payload in einfo.variants.values() {
                    for pty in payload.iter().rev() {
                        let inst = pty.subst(&map);
                        collect_discard_caps_for_ty(&inst, symbols, cap_analysis, visiting, out);
                    }
                }
            } else {
                for a in args {
                    collect_discard_caps_for_ty(a, symbols, cap_analysis, visiting, out);
                }
            }
            visiting.remove(name);
        }
        _ => {}
    }
}

fn expand_cap_names(symbols: &SymbolTable, names: &[String]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for u in names {
        out.extend(symbols.expand_cap_alias(u));
    }
    out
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

fn type_expr_head_name(ty: &TypeExpr) -> String {
    match ty {
        TypeExpr::Named { path, .. } => path.segments.join("."),
        _ => String::new(),
    }
}

fn impl_receiver_name(imp: &ImplDecl) -> String {
    imp.for_type
        .as_ref()
        .map(type_expr_head_name)
        .unwrap_or_else(|| type_expr_head_name(&imp.target_or_trait))
}

fn qualified_name(mod_prefix: Option<&str>, name: &str) -> String {
    match mod_prefix {
        Some(prefix) => format!("{prefix}::{name}"),
        None => name.to_string(),
    }
}

fn format_generics(sources: &HashMap<&str, &str>, generics: &[GenericParam]) -> Vec<String> {
    generics
        .iter()
        .map(|g| format_generic_param(sources, g))
        .collect()
}

fn format_fn_generics(
    sources: &HashMap<&str, &str>,
    impl_generics: &[GenericParam],
    fn_generics: &[GenericParam],
) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for g in impl_generics.iter().chain(fn_generics.iter()) {
        let raw_name = match g {
            GenericParam::Type { name, .. } | GenericParam::Cap { name, .. } => name.as_str(),
        };
        if seen.insert(raw_name) {
            out.push(format_generic_param(sources, g));
        }
    }
    out
}

fn format_generic_param(sources: &HashMap<&str, &str>, param: &GenericParam) -> String {
    match param {
        GenericParam::Type { name, bounds, .. } => {
            if bounds.is_empty() {
                name.clone()
            } else {
                let bs: Vec<String> = bounds
                    .iter()
                    .map(|b| format_type_bound(sources, b))
                    .collect();
                format!("{name}: {}", bs.join(" + "))
            }
        }
        GenericParam::Cap { name, .. } => format!("cap {name}"),
    }
}

fn format_type_bound(sources: &HashMap<&str, &str>, bound: &TypeBound) -> String {
    let name = bound.path.segments.join(".");
    if bound.args.is_empty() {
        name
    } else {
        let rendered: Vec<String> = bound
            .args
            .iter()
            .map(|a| format_type_expr(sources, a))
            .collect();
        format!("{name}<{}>", rendered.join(", "))
    }
}

fn extract_type_param_names(generics: &[GenericParam]) -> Vec<String> {
    generics
        .iter()
        .filter_map(|g| match g {
            GenericParam::Type { name, .. } => Some(name.clone()),
            GenericParam::Cap { .. } => None,
        })
        .collect()
}

fn slice_span<'a>(sources: &HashMap<&str, &'a str>, span: &Span) -> Option<&'a str> {
    let src = sources.get(span.file.as_str())?;
    if span.start <= span.end && span.end <= src.len() {
        src.get(span.start..span.end)
    } else {
        None
    }
}

fn expr_snippet(sources: &HashMap<&str, &str>, expr: &Expr) -> String {
    slice_span(sources, &expr.span)
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| "<expr>".to_string())
}

fn format_type_expr(sources: &HashMap<&str, &str>, ty: &TypeExpr) -> String {
    match ty {
        TypeExpr::Named { path, args, .. } => {
            let name = path.segments.join(".");
            if args.is_empty() {
                name
            } else {
                let rendered: Vec<String> =
                    args.iter().map(|a| format_type_expr(sources, a)).collect();
                format!("{name}<{}>", rendered.join(", "))
            }
        }
        TypeExpr::Static { inner, .. } => format!("static {}", format_type_expr(sources, inner)),
        TypeExpr::Tuple { elems, .. } => match elems.len() {
            0 => "()".to_string(),
            1 => format!("({})", format_type_expr(sources, &elems[0])),
            _ => {
                let rendered: Vec<String> =
                    elems.iter().map(|e| format_type_expr(sources, e)).collect();
                format!("({})", rendered.join(", "))
            }
        },
        TypeExpr::Array { elem, len, .. } => {
            format!(
                "[{}; {}]",
                format_type_expr(sources, elem),
                expr_snippet(sources, len)
            )
        }
        TypeExpr::Fn {
            params, ret, uses, ..
        } => {
            let ps: Vec<String> = params
                .iter()
                .map(|p| match p.mode {
                    ParamMode::Borrow => format_type_expr(sources, &p.ty),
                    ParamMode::Inout => format!("inout {}", format_type_expr(sources, &p.ty)),
                    ParamMode::Take => format!("take {}", format_type_expr(sources, &p.ty)),
                })
                .collect();
            let ret_str = match ret {
                Some(r) => {
                    let mut s = format_type_expr(sources, &r.ty);
                    if !r.errors.is_empty() {
                        let errs: Vec<String> =
                            r.errors.iter().map(|e| e.segments.join(".")).collect();
                        s.push_str(" ! ");
                        s.push_str(&errs.join(" | "));
                    }
                    s
                }
                None => "()".to_string(),
            };
            let uses_str = if uses.is_empty() {
                String::new()
            } else {
                let us: Vec<String> = uses.iter().map(|u| u.segments.join(".")).collect();
                format!(" uses [{}]", us.join(", "))
            };
            format!("fn({}) -> {}{}", ps.join(", "), ret_str, uses_str)
        }
        TypeExpr::Error(_) => "<error>".to_string(),
    }
}

fn extract_doc_comment(
    sources: &HashMap<&str, &str>,
    item_span: &Span,
    attrs: &[Attr],
) -> Option<String> {
    let src = sources.get(item_span.file.as_str())?;
    let anchor = attrs
        .first()
        .map_or(item_span.start, |a| a.span.start.min(item_span.start));
    if anchor > src.len() || !src.is_char_boundary(anchor) {
        return None;
    }

    let line_start = src[..anchor].rfind('\n').map_or(0, |idx| idx + 1);
    let mut cursor = line_start;
    let mut lines = Vec::new();
    let mut seen_doc = false;

    while cursor > 0 {
        let line_end = cursor - 1;
        if src.as_bytes().get(line_end) != Some(&b'\n') {
            break;
        }
        let prev_nl = src[..line_end].rfind('\n').map_or(0, |idx| idx + 1);
        let raw_line = src[prev_nl..line_end].trim_end_matches('\r');
        let trimmed = raw_line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("///") {
            let cleaned = rest.strip_prefix(' ').unwrap_or(rest);
            lines.push(cleaned.to_string());
            seen_doc = true;
            cursor = prev_nl;
        } else if !seen_doc && trimmed.starts_with('@') {
            cursor = prev_nl;
        } else {
            break;
        }
    }

    if lines.is_empty() {
        None
    } else {
        lines.reverse();
        Some(lines.join("\n"))
    }
}

fn block_has_unsafe(block: &Block) -> bool {
    block.stmts.iter().any(stmt_has_unsafe)
}

fn stmt_has_unsafe(stmt: &Stmt) -> bool {
    match &stmt.kind {
        StmtKind::Let { value, .. } | StmtKind::Fail(value) | StmtKind::Expr(value) => {
            expr_has_unsafe(value)
        }
        StmtKind::Return(Some(e)) => expr_has_unsafe(e),
        StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => false,
        StmtKind::While { cond, body, .. } => expr_has_unsafe(cond) || block_has_unsafe(body),
        StmtKind::For { iter, body, .. } => expr_has_unsafe(iter) || block_has_unsafe(body),
        StmtKind::With { bindings, body } => {
            bindings.iter().any(|b| expr_has_unsafe(&b.value)) || block_has_unsafe(body)
        }
        StmtKind::Assign { target, value } => expr_has_unsafe(target) || expr_has_unsafe(value),
    }
}

fn expr_has_unsafe(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Unsafe(_) => true,
        ExprKind::Ident(_)
        | ExprKind::SelfRef
        | ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Str(_)
        | ExprKind::Char(_)
        | ExprKind::Bool(_)
        | ExprKind::Error => false,
        ExprKind::Tuple(es) | ExprKind::Array(es) => es.iter().any(expr_has_unsafe),
        ExprKind::ArrayRepeat { elem, count } => expr_has_unsafe(elem) || expr_has_unsafe(count),
        ExprKind::Unary { expr: inner, .. }
        | ExprKind::Field { base: inner, .. }
        | ExprKind::Await(inner)
        | ExprKind::Try(inner) => expr_has_unsafe(inner),
        ExprKind::Binary { lhs, rhs, .. }
        | ExprKind::Index {
            base: lhs,
            index: rhs,
        } => expr_has_unsafe(lhs) || expr_has_unsafe(rhs),
        ExprKind::Call { callee, args } => {
            expr_has_unsafe(callee) || args.iter().any(|a| expr_has_unsafe(&a.value))
        }
        ExprKind::Closure { body, .. } => expr_has_unsafe(body),
        ExprKind::If {
            cond,
            then_block,
            else_branch,
        } => {
            expr_has_unsafe(cond)
                || block_has_unsafe(then_block)
                || else_branch.as_deref().is_some_and(expr_has_unsafe)
        }
        ExprKind::Match { scrutinee, arms } => {
            expr_has_unsafe(scrutinee)
                || arms.iter().any(|arm| match &arm.body {
                    ArmBody::Expr(e) | ArmBody::Fail(e) | ArmBody::Return(Some(e)) => {
                        expr_has_unsafe(e)
                    }
                    ArmBody::Return(None) | ArmBody::Break | ArmBody::Continue => false,
                })
        }
        ExprKind::Comptime(b) | ExprKind::Block(b) => block_has_unsafe(b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use faro_check::{check_workspace_detailed, SourceFile};
    use faro_diag::Span;
    use faro_syntax::ast::ParamMode;
    use faro_types::ty::ValueForm;
    use std::collections::BTreeSet;

    fn set(items: &[&str]) -> BTreeSet<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    fn audit_from_sources(files: &[(&str, &str)]) -> AuditReport {
        let src_files: Vec<SourceFile> = files
            .iter()
            .map(|(name, content)| SourceFile {
                name: (*name).to_string(),
                content: (*content).to_string(),
            })
            .collect();
        let checked = check_workspace_detailed(&src_files);
        assert!(
            checked.diagnostics.is_empty(),
            "unexpected diagnostics: {:#?}",
            checked.diagnostics
        );
        extract_audit(&checked, 7)
    }

    #[test]
    fn extracts_ledger_contract_types_pub_fn_doc_errors_and_clauses() {
        let src = r#"pub enum LedgerErr { Insufficient, Frozen }

pub struct Account {
    pub id: u64,
    pub balance: u64,
    pub frozen: bool,
    pub updated_at: u64,
    secret_tag: u64,
    invariant balance >= 0
}

/// 扣减账户余额并返回新余额；失败时账户余额与更新时间保持不变
pub fn debit(inout acc: Account, amount: u64) -> u64 ! LedgerErr uses [Clock]
contract {
    require amount > 0
    ensure  result == old(acc.balance) - amount
    ensure  acc.balance == result
    onfail  acc.balance == old(acc.balance)
    onfail  acc.updated_at == old(acc.updated_at)
} {
    if acc.frozen { fail LedgerErr.Frozen }
    if acc.balance < amount { fail LedgerErr.Insufficient }
    acc.balance = acc.balance - amount
    acc.updated_at = Clock.now()
    return acc.balance
}
"#;
        let report = audit_from_sources(&[("01_ledger_contract.faro", src)]);
        assert!(report.ok);
        assert_eq!(report.elapsed_ms, 7);
        assert_eq!(report.modules.len(), 1);
        let m = &report.modules[0];
        assert_eq!(m.module, "01_ledger_contract.faro");

        assert_eq!(m.types.len(), 2);
        let err_ty = &m.types[0];
        assert_eq!(err_ty.kind, TypeKind::Enum);
        assert_eq!(err_ty.name, "LedgerErr");
        assert_eq!(err_ty.variants.len(), 2);
        assert_eq!(err_ty.variants[0].name, "Insufficient");
        assert_eq!(err_ty.variants[1].name, "Frozen");

        let acc_ty = &m.types[1];
        assert_eq!(acc_ty.kind, TypeKind::Struct);
        assert_eq!(acc_ty.name, "Account");
        assert_eq!(acc_ty.value_form, ValueForm::Trivial);
        assert!(acc_ty.sendable);
        assert_eq!(acc_ty.fields.len(), 5);
        assert!(acc_ty.fields[0].is_pub);
        assert!(acc_ty.fields[0].cross_module_readonly);
        assert!(!acc_ty.fields[4].is_pub);
        assert!(!acc_ty.fields[4].cross_module_readonly);
        assert_eq!(acc_ty.invariants, vec!["balance >= 0"]);

        assert_eq!(m.pub_fns.len(), 1);
        let debit = &m.pub_fns[0];
        assert_eq!(
            debit.doc.as_deref(),
            Some("扣减账户余额并返回新余额；失败时账户余额与更新时间保持不变")
        );
        assert_eq!(debit.name, "debit");
        assert_eq!(debit.owner, None);
        assert!(debit.is_pub);
        assert_eq!(debit.params.len(), 2);
        assert_eq!(debit.params[0].mode, ParamMode::Inout);
        assert_eq!(debit.params[0].name, "acc");
        assert_eq!(debit.params[0].ty, "Account");
        assert!(!debit.params[0].is_self);
        assert_eq!(debit.ret_ty, "u64");
        assert_eq!(debit.declared_errors, set(&["LedgerErr"]));
        assert_eq!(
            debit.inferred_errors,
            set(&["LedgerErr.Frozen", "LedgerErr.Insufficient"])
        );
        assert_eq!(debit.declared_uses, vec!["Clock"]);
        assert_eq!(debit.expanded_uses, set(&["Clock"]));
        assert!(!debit.alloc);
        assert!(!debit.suspends);
        assert!(!debit.has_unsafe);
        assert_eq!(debit.verification.tier3_status, "not_enabled");

        let contract = debit.contract.as_ref().expect("debit contract");
        assert_eq!(contract.requires, vec!["amount > 0"]);
        assert_eq!(
            contract.ensures,
            vec![
                "result == old(acc.balance) - amount",
                "acc.balance == result",
            ]
        );
        assert_eq!(
            contract.onfails,
            vec![
                "acc.balance == old(acc.balance)",
                "acc.updated_at == old(acc.updated_at)",
            ]
        );
    }

    #[test]
    fn extracts_doc_comments_above_attributes_and_impl_methods() {
        let src = r#"// Non-doc comment should not attach

/// Unattached comment separated by blank line

/// Finds `key` in `xs`.
/// Returns first matching index.
@verify
pub fn find(xs: Slice<u32>, key: u32) -> Option<usize>
contract {
    ensure match result {
        Some(i) => i < xs.len() && xs[i] == key,
        None    => forall(0..xs.len(), |j| xs[j] != key),
    }
} {
    let mut i: usize = 0
    while i < xs.len() {
        if xs[i] == key { return Some(i) }
        i = i + 1
    }
    return None
}

pub struct Counter { pub n: u64 }

impl Counter {
    /// Increment counter by one.
    @verify
    pub fn inc(inout self) {
        self.n = self.n + 1
    }

    /// Plain method doc.
    pub fn get(self) -> u64 {
        return self.n
    }
}
"#;
        let report = audit_from_sources(&[("verify.faro", src)]);
        let m = &report.modules[0];
        assert_eq!(m.pub_fns.len(), 3);

        let find = &m.pub_fns[0];
        assert_eq!(
            find.doc.as_deref(),
            Some("Finds `key` in `xs`.\nReturns first matching index.")
        );
        assert_eq!(find.verification.tier3_status, "enabled (@verify)");
        assert!(find.contract.as_ref().unwrap().ensures[0].starts_with("match result"));

        let inc = &m.pub_fns[1];
        assert_eq!(inc.owner.as_deref(), Some("Counter"));
        assert_eq!(inc.name, "inc");
        assert_eq!(inc.doc.as_deref(), Some("Increment counter by one."));
        assert_eq!(inc.verification.tier3_status, "enabled (@verify)");
        assert!(inc.params[0].is_self);
        assert_eq!(inc.params[0].mode, ParamMode::Inout);
        assert_eq!(inc.params[0].ty, "Self");

        let get = &m.pub_fns[2];
        assert_eq!(get.owner.as_deref(), Some("Counter"));
        assert_eq!(get.doc.as_deref(), Some("Plain method doc."));
        assert_eq!(get.verification.tier3_status, "not_enabled");
    }

    #[test]
    fn extracts_cap_aliases_pub_mods_type_aliases_and_private_fns() {
        let src = r#"pub cap Db {
    fn ping(self) -> u64 uses [Alloc, Async]
}

pub cap Backend = [Alloc, Async, Db]

pub type UserId = u64

pub struct Req {
    pub uid: u64,
}

pub mod api {
    pub type Token = String

    pub struct ModInfo {
        pub version: u64,
    }

    pub fn handle(req: Req) -> u64 uses [Clock] {
        return helper(req.uid)
    }

    fn helper(v: u64) -> u64 {
        let _t = Clock.now()
        return v
    }
}

pub fn run_backend() -> u64 uses [Backend] {
    return Db.ping().await
}

fn top_priv() -> String {
    let _x: Vec<u64> = Vec.new()
    return "ok".to_string()
}
"#;
        let report = audit_from_sources(&[("aliases.faro", src)]);
        let m = &report.modules[0];

        let type_names: Vec<(&str, TypeKind)> =
            m.types.iter().map(|t| (t.name.as_str(), t.kind)).collect();
        assert_eq!(
            type_names,
            vec![
                ("UserId", TypeKind::TypeAlias),
                ("Req", TypeKind::Struct),
                ("api::Token", TypeKind::TypeAlias),
                ("api::ModInfo", TypeKind::Struct),
            ]
        );
        assert_eq!(m.types[0].alias_target.as_deref(), Some("u64"));
        assert_eq!(m.types[2].alias_target.as_deref(), Some("String"));
        assert_eq!(m.types[2].value_form, ValueForm::Shared);

        let handle = m
            .pub_fns
            .iter()
            .find(|f| f.name == "handle")
            .expect("api::handle");
        assert_eq!(handle.owner.as_deref(), Some("api"));
        assert_eq!(handle.expanded_uses, set(&["Clock"]));

        let run_backend = m
            .pub_fns
            .iter()
            .find(|f| f.name == "run_backend")
            .expect("run_backend");
        assert_eq!(run_backend.declared_uses, vec!["Backend"]);
        assert_eq!(run_backend.expanded_uses, set(&["Alloc", "Async", "Db"]));
        assert!(run_backend.alloc);
        assert!(run_backend.suspends);

        assert_eq!(m.private_fns.len(), 2);
        let api_helper = &m.private_fns[0];
        assert_eq!(api_helper.name, "helper");
        assert_eq!(api_helper.owner.as_deref(), Some("api"));
        assert_eq!(api_helper.inferred_uses, set(&["Clock"]));
        assert!(!api_helper.alloc);

        let top_priv = &m.private_fns[1];
        assert_eq!(top_priv.name, "top_priv");
        assert_eq!(top_priv.owner, None);
        assert_eq!(top_priv.inferred_uses, set(&["Alloc"]));
        assert!(top_priv.alloc);
    }

    #[test]
    fn extracts_with_cap_bindings_and_digested_caps() {
        let src = r#"pub cap Db {
    fn query(self) -> u64
}

pub struct PgDb {}

impl Db for PgDb uses [Net, Alloc] {
    fn query(self) -> u64 {
        let _v: Vec<u64> = Vec.new()
        return 1
    }
}

fn use_db() -> u64 {
    return Db.query()
}

pub fn run(pg: PgDb) -> u64 uses [Net, Alloc] {
    let f: fn() -> u64 uses [Net, Alloc] = || {
        let inner = PgDb()
        with { Db: inner } {
            use_db()
        }
    }
    with { Db: pg } {
        return use_db() + f()
    }
}
"#;
        let report = audit_from_sources(&[("caps.faro", src)]);
        let m = &report.modules[0];

        assert_eq!(m.cap_bindings.len(), 2);
        for binding in &m.cap_bindings {
            assert_eq!(binding.enclosing_fn, "run");
            assert_eq!(binding.cap_name, "Db");
            assert_eq!(binding.impl_ty, "PgDb");
            assert!(!binding.is_inout);
            assert_eq!(binding.digested_caps, set(&["Alloc", "Net"]));
        }
    }

    #[test]
    fn extracts_kernel_uart_unsafe_inventory_and_unique_discards() {
        let src = r#"@repr(C)
pub struct Ns16550Regs {
    thr: Volatile<u8>,
    _reserved: [u8; 4],
    lsr: Volatile<u8>,
}

pub cap Uart {
    fn write_byte(inout self, b: u8)
}

pub unique struct Ns16550 {
    regs: Mmio<Ns16550Regs>,
}

impl Ns16550 {
    pub fn new(take regs: Mmio<Ns16550Regs>) -> Ns16550 {
        return Ns16550(regs: regs)
    }
}

impl Uart for Ns16550 uses [Hardware] {
    fn write_byte(inout self, b: u8) {
        while (self.regs.lsr.read() & 0x20) == 0 {}
        self.regs.thr.write(b)
    }
}

fn console_print(s: str) {
    for b in s.bytes() { Uart.write_byte(b) }
}

@export("C")
@section(".text.boot")
pub fn kmain() -> Never uses [Hardware] {
    let regs: Mmio<Ns16550Regs> = unsafe { Hardware.map(0x1000_0000) }
    let mut uart0 = Ns16550.new(regs)
    with { Uart: inout uart0 } {
        console_print("hello, faro\n")
    }
    while true {}
}
"#;
        let report = audit_from_sources(&[("06_kernel_uart.faro", src)]);
        let m = &report.modules[0];

        let ns = m
            .types
            .iter()
            .find(|t| t.name == "Ns16550")
            .expect("Ns16550 type");
        assert_eq!(ns.kind, TypeKind::UniqueStruct);
        assert_eq!(ns.value_form, ValueForm::Unique);
        assert!(ns.sendable);

        let write_byte = m
            .pub_fns
            .iter()
            .find(|f| f.owner.as_deref() == Some("Ns16550") && f.name == "write_byte")
            .expect("Ns16550.write_byte");
        assert_eq!(write_byte.expanded_uses, set(&["Hardware"]));

        let kmain = m.pub_fns.iter().find(|f| f.name == "kmain").expect("kmain");
        assert!(kmain.has_unsafe);

        assert_eq!(m.private_fns.len(), 1);
        assert_eq!(m.private_fns[0].name, "console_print");
        assert_eq!(m.private_fns[0].inferred_uses, set(&["Uart"]));

        assert_eq!(m.cap_bindings.len(), 1);
        assert_eq!(m.cap_bindings[0].enclosing_fn, "kmain");
        assert_eq!(m.cap_bindings[0].cap_name, "Uart");
        assert_eq!(m.cap_bindings[0].impl_ty, "Ns16550");
        assert!(m.cap_bindings[0].is_inout);
        assert_eq!(m.cap_bindings[0].digested_caps, set(&["Hardware"]));

        assert_eq!(m.unsafe_items.len(), 2);
        assert_eq!(m.unsafe_items[0].kind, UnsafeKind::UnsafeBlock);
        assert_eq!(m.unsafe_items[0].enclosing_fn.as_deref(), Some("kmain"));
        assert_eq!(m.unsafe_items[1].kind, UnsafeKind::HardwareMap);
        assert_eq!(m.unsafe_items[1].enclosing_fn.as_deref(), Some("kmain"));
        assert!(m.unsafe_items[1].detail.contains("0x1000_0000"));

        assert_eq!(m.unique_discards.len(), 1);
        assert_eq!(m.unique_discards[0].type_name, "Ns16550");
        assert!(!m.unique_discards[0].custom_discard);
        assert_eq!(m.unique_discards[0].drop_order, vec!["regs"]);
        assert!(m.unique_discards[0].discard_caps.is_empty());
    }

    #[test]
    fn extracts_static_mut_extern_calls_shadowing_and_unique_discard_variants() {
        let src = r#"static mut BOOT_STACK: [u8; 64] = [0; 64]

extern "C" {
    fn memcmp(a: Ptr<u8>, b: Ptr<u8>, n: usize) -> i32
}

pub unique struct CustomRes {
    fd: u64,
}

impl CustomRes {
    pub fn discard(take self) uses [Ffi] {
        let _ = self.fd
    }
}

pub unique struct WrapperRes {
    tag: u64,
    inner: CustomRes,
}

pub fn call_extern(a: Ptr<u8>, b: Ptr<u8>, n: usize) -> i32 uses [Ffi] {
    return unsafe { memcmp(a, b, n) }
}

pub fn shadowed_not_extern() -> u64 {
    let memcmp: fn(u64) -> u64 = |x| x
    return memcmp(42)
}

@panic_handler
pub fn on_panic(info: PanicInfo) -> Never uses [Hardware] {
    while true { unsafe { Hardware.asm("wfi") } }
}
"#;
        let report = audit_from_sources(&[("sys.faro", src)]);
        let m = &report.modules[0];

        let kinds: Vec<UnsafeKind> = m.unsafe_items.iter().map(|u| u.kind).collect();
        assert_eq!(
            kinds,
            vec![
                UnsafeKind::StaticMut,
                UnsafeKind::ExternDecl,
                UnsafeKind::UnsafeBlock,
                UnsafeKind::ExternCall,
                UnsafeKind::UnsafeBlock,
                UnsafeKind::HardwareAsm,
            ]
        );
        assert_eq!(m.unsafe_items[0].enclosing_fn, None);
        assert!(m.unsafe_items[0].detail.contains("BOOT_STACK"));
        assert_eq!(m.unsafe_items[1].enclosing_fn, None);
        assert_eq!(m.unsafe_items[1].detail, "extern \"C\" { fn memcmp }");
        assert_eq!(
            m.unsafe_items[3].enclosing_fn.as_deref(),
            Some("call_extern")
        );
        assert_eq!(m.unsafe_items[3].detail, "memcmp");
        assert_eq!(m.unsafe_items[5].enclosing_fn.as_deref(), Some("on_panic"));
        assert!(m.unsafe_items[5].detail.contains("wfi"));

        assert_eq!(m.unique_discards.len(), 2);
        let custom = &m.unique_discards[0];
        assert_eq!(custom.type_name, "CustomRes");
        assert!(custom.custom_discard);
        assert!(custom.drop_order.is_empty());
        assert_eq!(custom.discard_caps, set(&["Ffi"]));

        let wrapper = &m.unique_discards[1];
        assert_eq!(wrapper.type_name, "WrapperRes");
        assert!(!wrapper.custom_discard);
        assert_eq!(wrapper.drop_order, vec!["inner", "tag"]);
        assert_eq!(wrapper.discard_caps, set(&["Ffi"]));
    }

    #[test]
    fn returns_error_report_on_diagnostics_and_guards_bad_utf8_spans() {
        let checked = check_workspace_detailed(&[SourceFile {
            name: "bad.faro".into(),
            content: "pub fn f() -> u64 { return Clock.now() }\n".into(),
        }]);
        let report = extract_audit(&checked, 12);
        assert!(!report.ok);
        assert_eq!(report.elapsed_ms, 12);
        assert_eq!(report.diagnostics, checked.diagnostics);
        assert!(report.modules.is_empty());

        let mut sources = HashMap::new();
        sources.insert("u.faro", "中€");
        assert_eq!(slice_span(&sources, &Span::new("u.faro", 1, 4)), None);
        assert_eq!(slice_span(&sources, &Span::new("u.faro", 0, 100)), None);
        assert_eq!(slice_span(&sources, &Span::new("u.faro", 0, 3)), Some("中"));
    }

    #[test]
    fn audits_multi_file_workspace_via_audit_workspace() {
        let files = vec![
            SourceFile {
                name: "db.faro".into(),
                content: r#"pub enum DbErr { NotFound, Timeout }

pub cap Db {
    fn find(self, id: u64) -> u64 ! DbErr
}

pub struct PgDb {}

impl Db for PgDb uses [Net, Alloc] {
    fn find(self, id: u64) -> u64 ! DbErr {
        let _buf: Vec<u64> = Vec.new()
        if id == 0 {
            fail DbErr.NotFound
        }
        return id
    }
}
"#
                .into(),
            },
            SourceFile {
                name: "app.faro".into(),
                content: r#"/// Lookup handler using concrete PgDb.
pub fn handle(pg: PgDb, id: u64) -> u64 ! DbErr uses [Net, Alloc] {
    with { Db: pg } {
        return Db.find(id)?
    }
}
"#
                .into(),
            },
        ];

        let report = crate::audit_workspace(&files);
        assert!(
            report.ok,
            "unexpected diagnostics: {:#?}",
            report.diagnostics
        );
        assert_eq!(report.modules.len(), 2);

        let app = &report.modules[1];
        assert_eq!(app.module, "app.faro");
        assert_eq!(app.pub_fns.len(), 1);
        assert_eq!(
            app.pub_fns[0].doc.as_deref(),
            Some("Lookup handler using concrete PgDb.")
        );
        assert_eq!(app.pub_fns[0].inferred_errors, set(&["DbErr.*"]));
        assert_eq!(app.cap_bindings.len(), 1);
        assert_eq!(app.cap_bindings[0].enclosing_fn, "handle");
        assert_eq!(app.cap_bindings[0].cap_name, "Db");
        assert_eq!(app.cap_bindings[0].impl_ty, "PgDb");
        assert_eq!(app.cap_bindings[0].digested_caps, set(&["Alloc", "Net"]));
    }

    #[test]
    fn extracts_paren_extern_calls_private_impl_methods_private_unique_and_nested_with() {
        let src = r#"extern "C" {
    fn memcmp(a: Ptr<u8>, b: Ptr<u8>, n: usize) -> i32
}

pub cap CapA {
    fn op(self) -> u64
}

pub cap CapB {
    fn op(self) -> u64
}

pub struct MultiImpl {}

impl CapA for MultiImpl uses [Net] {
    fn op(self) -> u64 { return 1 }
}

impl CapB for MultiImpl uses [Clock] {
    fn op(self) -> u64 { return Clock.now() }
}

unique struct PrivateRes {
    first: u64,
    second: u64,
}

impl PrivateRes {
    fn helper_clock(self) -> u64 {
        return Clock.now()
    }

    pub fn run_with(self, m: MultiImpl) -> u64 uses [Net] {
        with { CapA: m } {
            return CapA.op()
        }
    }
}

pub mod nested {
    pub fn run_with(m: MultiImpl) -> u64 uses [Clock] {
        with { CapB: m } {
            return CapB.op()
        }
    }

    fn memcmp(x: u64) -> u64 {
        return x + 1
    }

    pub fn calls_mod_shadow() -> u64 {
        return (memcmp)(10)
    }
}

pub fn paren_extern(a: Ptr<u8>, b: Ptr<u8>, n: usize) -> i32 uses [Ffi] {
    return unsafe { (memcmp)(a, b, n) }
}
"#;
        let report = audit_from_sources(&[("edge.faro", src)]);
        let m = &report.modules[0];

        // Private unique struct must appear in unique_discards but not in exported types
        assert!(!m.types.iter().any(|t| t.name == "PrivateRes"));
        assert_eq!(m.unique_discards.len(), 1);
        assert_eq!(m.unique_discards[0].type_name, "PrivateRes");
        assert!(!m.unique_discards[0].custom_discard);
        assert_eq!(m.unique_discards[0].drop_order, vec!["second", "first"]);

        // Private inherent impl method appears in private_fns with owner + inferred_uses
        assert_eq!(m.private_fns.len(), 2);
        let priv_method = m
            .private_fns
            .iter()
            .find(|f| f.name == "helper_clock")
            .expect("PrivateRes.helper_clock");
        assert_eq!(priv_method.owner.as_deref(), Some("PrivateRes"));
        assert_eq!(priv_method.inferred_uses, set(&["Clock"]));

        // Same-named methods across CapA/CapB impls must not bleed expanded_uses
        let cap_ops: Vec<&FnAudit> = m.pub_fns.iter().filter(|f| f.name == "op").collect();
        assert_eq!(cap_ops.len(), 2);
        assert_eq!(cap_ops[0].expanded_uses, set(&["Net"]));
        assert_eq!(cap_ops[1].expanded_uses, set(&["Clock"]));

        // `with` bindings inside impl method and inline mod fn
        assert_eq!(m.cap_bindings.len(), 2);
        assert_eq!(m.cap_bindings[0].enclosing_fn, "PrivateRes.run_with");
        assert_eq!(m.cap_bindings[0].cap_name, "CapA");
        assert_eq!(m.cap_bindings[0].impl_ty, "MultiImpl");
        assert_eq!(m.cap_bindings[0].digested_caps, set(&["Net"]));

        assert_eq!(m.cap_bindings[1].enclosing_fn, "nested::run_with");
        assert_eq!(m.cap_bindings[1].cap_name, "CapB");
        assert_eq!(m.cap_bindings[1].impl_ty, "MultiImpl");
        assert_eq!(m.cap_bindings[1].digested_caps, set(&["Clock"]));

        // Parenthesized `(memcmp)(a, b, n)` in paren_extern is ExternCall,
        // while `(memcmp)(10)` in nested::calls_mod_shadow is NOT (shadowed by nested::memcmp)
        let extern_calls: Vec<&UnsafeItemAudit> = m
            .unsafe_items
            .iter()
            .filter(|u| u.kind == UnsafeKind::ExternCall)
            .collect();
        assert_eq!(extern_calls.len(), 1);
        assert_eq!(
            extern_calls[0].enclosing_fn.as_deref(),
            Some("paren_extern")
        );
        assert_eq!(extern_calls[0].detail, "memcmp");
    }

    #[test]
    fn with_digested_caps_excludes_structural_method_level_caps() {
        let src = r#"pub cap Db {
    fn find_user(self, id: u64) -> u64 uses [Alloc, Async]
}

pub struct PgPool {}

impl Db for PgPool uses [Net] {
    fn find_user(self, id: u64) -> u64 uses [Alloc, Async] {
        let _v: Vec<u64> = Vec.new()
        return id
    }
}

pub fn run(pg: PgPool) -> u64 uses [Alloc, Async, Net] {
    with { Db: pg } {
        return Db.find_user(1).await
    }
}
"#;
        let report = audit_from_sources(&[("digested.faro", src)]);
        let m = &report.modules[0];

        assert_eq!(m.cap_bindings.len(), 1);
        assert_eq!(m.cap_bindings[0].cap_name, "Db");
        assert_eq!(m.cap_bindings[0].impl_ty, "PgPool");
        assert_eq!(m.cap_bindings[0].digested_caps, set(&["Net"]));
    }

    #[test]
    fn extracts_disambiguated_impl_trait_errors_and_fn_generics() {
        let src = r#"pub enum ErrA { One, UnusedA }
pub enum ErrB { Two, UnusedB }

pub cap CapA {
    fn op(self) -> u64 ! ErrA
}

pub cap CapB {
    fn op(self) -> u64 ! ErrB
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

pub trait BoundA {}
pub trait BoundB {}

pub struct Boxed<T> {
    pub val: T,
}

impl<T> Boxed<T> {
    pub fn get_or<U>(take self, _other: U) -> T {
        return self.val
    }
}

pub fn bounded<T: BoundA + BoundB>(take x: T) -> T {
    return x
}

pub fn map<T, U, cap C>(xs: Slice<T>, f: fn(T) -> U uses [C]) -> Vec<U> uses [Alloc, C] {
    let mut out: Vec<U> = Vec.new()
    for x in xs {
        out.push(f(x))
    }
    return out
}
"#;
        let report = audit_from_sources(&[("generics_impls.faro", src)]);
        let m = &report.modules[0];

        let op_a = m
            .pub_fns
            .iter()
            .find(|f| f.name == "op" && f.impl_trait.as_deref() == Some("CapA"))
            .expect("CapA for MultiImpl.op");
        assert_eq!(op_a.owner.as_deref(), Some("MultiImpl"));
        assert_eq!(op_a.inferred_errors, set(&["ErrA.One"]));

        let op_b = m
            .pub_fns
            .iter()
            .find(|f| f.name == "op" && f.impl_trait.as_deref() == Some("CapB"))
            .expect("CapB for MultiImpl.op");
        assert_eq!(op_b.owner.as_deref(), Some("MultiImpl"));
        assert_eq!(op_b.inferred_errors, set(&["ErrB.Two"]));

        let get_or = m
            .pub_fns
            .iter()
            .find(|f| f.name == "get_or")
            .expect("Boxed.get_or");
        assert_eq!(get_or.owner.as_deref(), Some("Boxed"));
        assert_eq!(get_or.impl_trait, None);
        assert_eq!(get_or.generics, vec!["T", "U"]);

        let bounded = m
            .pub_fns
            .iter()
            .find(|f| f.name == "bounded")
            .expect("bounded");
        assert_eq!(bounded.generics, vec!["T: BoundA + BoundB"]);

        let map_fn = m.pub_fns.iter().find(|f| f.name == "map").expect("map");
        assert_eq!(map_fn.generics, vec!["T", "U", "cap C"]);
    }
}

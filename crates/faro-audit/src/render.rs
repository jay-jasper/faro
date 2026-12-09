use crate::model::*;
use faro_diag::{escape_json_str, write_diagnostic, Span};
use faro_syntax::ast::ParamMode;
use faro_types::ty::ValueForm;
use std::collections::BTreeSet;
use std::fmt::Write as _;

/// Render an [`AuditReport`] as human-readable §3.6 text without function implementation bodies.
pub fn render_text(report: &AuditReport, show_private: bool) -> String {
    let mut out = String::new();
    if !report.ok {
        let _ = writeln!(
            out,
            "audit failed ({} diagnostic(s)):",
            report.diagnostics.len()
        );
        for diag in &report.diagnostics {
            let _ = writeln!(
                out,
                "  [{}] {} {}:{}-{} {}",
                diag.code,
                diag.severity.as_str(),
                diag.span.file,
                diag.span.start,
                diag.span.end,
                diag.message
            );
        }
        return out;
    }

    for (idx, module) in report.modules.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        render_module_text(&mut out, module, show_private);
    }
    out
}

/// Render an [`AuditReport`] as deterministic, strictly valid JSON.
pub fn render_json(report: &AuditReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        r#"{{"ok":{},"elapsed_ms":{},"diagnostics":["#,
        bool_str(report.ok),
        report.elapsed_ms
    );
    write_json_array(&mut out, &report.diagnostics, |buf, diag| {
        write_diagnostic(buf, diag);
    });
    out.push_str(r#"],"modules":["#);
    write_json_array(&mut out, &report.modules, write_module_json);
    out.push_str("]}");
    out
}

fn render_module_text(out: &mut String, module: &ModuleAudit, show_private: bool) {
    let _ = writeln!(out, "=== module: {} ===", module.module);
    let mut has_emitted_section = false;

    if !module.types.is_empty() {
        has_emitted_section = true;
        for ty in &module.types {
            render_type_text(out, ty);
        }
    }

    if !module.pub_fns.is_empty() {
        if has_emitted_section {
            out.push('\n');
        }
        has_emitted_section = true;
        for (idx, func) in module.pub_fns.iter().enumerate() {
            if idx > 0 {
                out.push('\n');
            }
            render_pub_fn_text(out, func);
        }
    }

    if !module.private_fns.is_empty() {
        if has_emitted_section {
            out.push('\n');
        }
        has_emitted_section = true;
        if !show_private {
            let _ = writeln!(
                out,
                "private fns: {} (use --show-private to expand)",
                module.private_fns.len()
            );
        } else {
            out.push_str("private fns:\n");
            for pf in &module.private_fns {
                let full_name = format_fn_name(pf.owner.as_deref(), &pf.name);
                let uses = join_set(&pf.inferred_uses, ", ");
                let _ = writeln!(
                    out,
                    "  fn {full_name}   uses [{uses}]   alloc: {} · suspends: {} · unsafe: {}",
                    yes_no(pf.alloc),
                    yes_no(pf.suspends),
                    yes_none(pf.has_unsafe)
                );
            }
        }
    }

    if !module.cap_bindings.is_empty() {
        if has_emitted_section {
            out.push('\n');
        }
        has_emitted_section = true;
        out.push_str("cap bindings (with):\n");
        for binding in &module.cap_bindings {
            let inout = if binding.is_inout { "inout " } else { "" };
            let digested = join_set(&binding.digested_caps, ", ");
            let _ = writeln!(
                out,
                "  in {}: {} -> {}{}   digested: [{}]   ({}:{}..{})",
                binding.enclosing_fn,
                binding.cap_name,
                inout,
                binding.impl_ty,
                digested,
                binding.span.file,
                binding.span.start,
                binding.span.end
            );
        }
    }

    if !module.unsafe_items.is_empty() {
        if has_emitted_section {
            out.push('\n');
        }
        has_emitted_section = true;
        out.push_str("unsafe inventory:\n");
        for item in &module.unsafe_items {
            let scope = item.enclosing_fn.as_deref().unwrap_or("<module>");
            let _ = writeln!(
                out,
                "  [{}] {}: {}   ({}:{}..{})",
                item.kind.as_str(),
                scope,
                item.detail,
                item.span.file,
                item.span.start,
                item.span.end
            );
        }
    }

    if !module.unique_discards.is_empty() {
        if has_emitted_section {
            out.push('\n');
        }
        out.push_str("unique discard:\n");
        for discard in &module.unique_discards {
            let mode_desc = if discard.custom_discard {
                "custom discard(take self)".to_string()
            } else if discard.drop_order.is_empty() {
                "default drop (no fields)".to_string()
            } else {
                format!(
                    "default reverse-field drop [{}]",
                    discard.drop_order.join(", ")
                )
            };
            let caps = join_set(&discard.discard_caps, ", ");
            let _ = writeln!(
                out,
                "  {}: {}   caps: [{}]   ({}:{}..{})",
                discard.type_name,
                mode_desc,
                caps,
                discard.span.file,
                discard.span.start,
                discard.span.end
            );
        }
    }
}

fn render_type_text(out: &mut String, ty: &TypeAudit) {
    render_doc_lines(out, ty.doc.as_deref());
    let generics = if ty.generics.is_empty() {
        String::new()
    } else {
        format!("<{}>", ty.generics.join(", "))
    };
    let form = value_form_str(ty.value_form);
    let sendable = if ty.sendable { "sendable" } else { "!sendable" };

    match ty.kind {
        TypeKind::Struct | TypeKind::ViewStruct | TypeKind::UniqueStruct => {
            let _ = writeln!(
                out,
                "{} {}{}   [{form} · {sendable}]",
                ty.kind.as_str(),
                ty.name,
                generics
            );
            for field in &ty.fields {
                let vis = if field.is_pub { "pub " } else { "" };
                let note = if field.cross_module_readonly {
                    "   (cross-module read-only)"
                } else {
                    ""
                };
                let _ = writeln!(out, "  {vis}{}: {}{note}", field.name, field.ty);
            }
            for inv in &ty.invariants {
                write_indented_clause(out, "  ", "invariant ", inv);
            }
        }
        TypeKind::Enum => {
            let variants: Vec<String> = ty
                .variants
                .iter()
                .map(|v| {
                    if v.payload.is_empty() {
                        v.name.clone()
                    } else {
                        format!("{}({})", v.name, v.payload.join(", "))
                    }
                })
                .collect();
            if variants.is_empty() {
                let _ = writeln!(
                    out,
                    "enum {}{} {{}}   [{form} · {sendable}]",
                    ty.name, generics
                );
            } else {
                let _ = writeln!(
                    out,
                    "enum {}{} {{ {} }}   [{form} · {sendable}]",
                    ty.name,
                    generics,
                    variants.join(", ")
                );
            }
        }
        TypeKind::TypeAlias => {
            let target = ty.alias_target.as_deref().unwrap_or("_");
            let _ = writeln!(
                out,
                "type {}{} = {}   [{form} · {sendable}]",
                ty.name, generics, target
            );
        }
    }
}

fn render_pub_fn_text(out: &mut String, func: &FnAudit) {
    render_doc_lines(out, func.doc.as_deref());
    let vis = if func.is_pub { "pub fn " } else { "fn " };
    let full_name = format_fn_name(func.owner.as_deref(), &func.name);
    let generics = if func.generics.is_empty() {
        String::new()
    } else {
        format!("<{}>", func.generics.join(", "))
    };
    let params: Vec<String> = func.params.iter().map(format_param).collect();
    let err_suffix = if func.declared_errors.is_empty() {
        String::new()
    } else {
        format!(" ! {}", join_set(&func.declared_errors, " | "))
    };
    let trait_suffix = match &func.impl_trait {
        Some(tr) => format!("   [impl {tr}]"),
        None => String::new(),
    };
    let _ = writeln!(
        out,
        "{vis}{full_name}{generics}({}) -> {}{err_suffix}{trait_suffix}",
        params.join(", "),
        func.ret_ty
    );

    let uses = join_set(&func.expanded_uses, ", ");
    let _ = writeln!(
        out,
        "  uses [{uses}]   alloc: {} · suspends: {} · unsafe: {}",
        yes_no(func.alloc),
        yes_no(func.suspends),
        yes_none(func.has_unsafe)
    );

    if !func.inferred_errors.is_empty() {
        let _ = writeln!(
            out,
            "  errors (inferred): {}",
            join_set(&func.inferred_errors, " | ")
        );
    } else if !func.declared_errors.is_empty() {
        out.push_str("  errors (inferred): none\n");
    }

    if let Some(contract) = &func.contract {
        out.push_str("  contract\n");
        for req in &contract.requires {
            write_indented_clause(out, "    ", "require ", req);
        }
        for ens in &contract.ensures {
            write_indented_clause(out, "    ", "ensure ", ens);
        }
        for onf in &contract.onfails {
            write_indented_clause(out, "    ", "onfail ", onf);
        }
    }

    let tier2 = match func.verification.tier2_passed {
        Some(true) => "Tier 2 passed",
        Some(false) => "Tier 2 failed",
        None => "Tier 2 not run",
    };
    let kill_rate = match func.verification.kill_rate_pct {
        Some(pct) => format!("kill rate {pct}%"),
        None => "kill rate n/a".to_string(),
    };
    let _ = writeln!(
        out,
        "  verification: {tier2} · {kill_rate} · Tier 3: {}",
        func.verification.tier3_status
    );
}

fn render_doc_lines(out: &mut String, doc: Option<&str>) {
    let Some(doc) = doc else {
        return;
    };
    for line in doc.lines() {
        if line.is_empty() {
            out.push_str("///\n");
        } else {
            let _ = writeln!(out, "/// {line}");
        }
    }
}

fn write_indented_clause(out: &mut String, base_indent: &str, prefix: &str, expr: &str) {
    let mut lines = expr.lines();
    let Some(first) = lines.next() else {
        return;
    };
    let _ = writeln!(out, "{base_indent}{prefix}{first}");

    let rest: Vec<&str> = lines.collect();
    if rest.is_empty() {
        return;
    }

    let min_indent = rest
        .iter()
        .filter(|line| !line.trim().is_empty())
        .map(|line| leading_ws_bytes(line))
        .min()
        .unwrap_or(0);

    let max_rel_indent = rest
        .iter()
        .filter(|line| !line.trim().is_empty())
        .map(|line| leading_ws_bytes(line) - min_indent)
        .max()
        .unwrap_or(0);
    let extra_indent = if max_rel_indent == 0 { "  " } else { "" };

    for line in rest {
        if line.trim().is_empty() {
            out.push('\n');
        } else {
            let stripped = &line[min_indent..];
            let _ = writeln!(out, "{base_indent}{extra_indent}{stripped}");
        }
    }
}

fn leading_ws_bytes(line: &str) -> usize {
    line.bytes()
        .take_while(|b| matches!(b, b' ' | b'\t'))
        .count()
}

fn format_fn_name(owner: Option<&str>, name: &str) -> String {
    match owner {
        Some(owner) => format!("{owner}.{name}"),
        None => name.to_string(),
    }
}

fn format_param(param: &ParamAudit) -> String {
    let mode = match param.mode {
        ParamMode::Borrow => "",
        ParamMode::Inout => "inout ",
        ParamMode::Take => "take ",
    };
    if param.is_self {
        format!("{mode}self")
    } else {
        format!("{mode}{}: {}", param.name, param.ty)
    }
}

fn join_set(set: &BTreeSet<String>, sep: &str) -> String {
    set.iter().cloned().collect::<Vec<_>>().join(sep)
}

fn yes_no(val: bool) -> &'static str {
    if val {
        "yes"
    } else {
        "no"
    }
}

fn yes_none(val: bool) -> &'static str {
    if val {
        "yes"
    } else {
        "none"
    }
}

fn value_form_str(form: ValueForm) -> &'static str {
    match form {
        ValueForm::Trivial => "trivial",
        ValueForm::Shared => "shared",
        ValueForm::Owned => "owned",
        ValueForm::Unique => "unique",
        ValueForm::View => "view",
    }
}

fn param_mode_str(mode: ParamMode) -> &'static str {
    match mode {
        ParamMode::Borrow => "borrow",
        ParamMode::Inout => "inout",
        ParamMode::Take => "take",
    }
}

fn bool_str(b: bool) -> &'static str {
    if b {
        "true"
    } else {
        "false"
    }
}

fn write_module_json(out: &mut String, module: &ModuleAudit) {
    let _ = write!(
        out,
        r#"{{"module":{},"types":["#,
        escape_json_str(&module.module)
    );
    write_json_array(out, &module.types, write_type_json);
    out.push_str(r#"],"pub_fns":["#);
    write_json_array(out, &module.pub_fns, write_pub_fn_json);
    out.push_str(r#"],"private_fns":["#);
    write_json_array(out, &module.private_fns, write_private_fn_json);
    out.push_str(r#"],"cap_bindings":["#);
    write_json_array(out, &module.cap_bindings, write_cap_binding_json);
    out.push_str(r#"],"unsafe_items":["#);
    write_json_array(out, &module.unsafe_items, write_unsafe_item_json);
    out.push_str(r#"],"unique_discards":["#);
    write_json_array(out, &module.unique_discards, write_unique_discard_json);
    out.push_str("]}");
}

fn write_type_json(out: &mut String, ty: &TypeAudit) {
    out.push_str(r#"{"doc":"#);
    write_opt_str(out, ty.doc.as_deref());
    let _ = write!(
        out,
        r#","kind":{},"name":{},"generics":["#,
        escape_json_str(ty.kind.as_str()),
        escape_json_str(&ty.name)
    );
    write_str_iter(out, ty.generics.iter().map(String::as_str));
    let _ = write!(
        out,
        r#"],"value_form":{},"sendable":{},"fields":["#,
        escape_json_str(value_form_str(ty.value_form)),
        bool_str(ty.sendable)
    );
    write_json_array(out, &ty.fields, write_field_json);
    out.push_str(r#"],"variants":["#);
    write_json_array(out, &ty.variants, write_variant_json);
    out.push_str(r#"],"invariants":["#);
    write_str_iter(out, ty.invariants.iter().map(String::as_str));
    out.push_str(r#"],"alias_target":"#);
    write_opt_str(out, ty.alias_target.as_deref());
    out.push_str(r#","span":"#);
    write_span_json(out, &ty.span);
    out.push('}');
}

fn write_field_json(out: &mut String, field: &FieldAudit) {
    let _ = write!(
        out,
        r#"{{"is_pub":{},"name":{},"ty":{},"cross_module_readonly":{},"span":"#,
        bool_str(field.is_pub),
        escape_json_str(&field.name),
        escape_json_str(&field.ty),
        bool_str(field.cross_module_readonly)
    );
    write_span_json(out, &field.span);
    out.push('}');
}

fn write_variant_json(out: &mut String, variant: &VariantAudit) {
    let _ = write!(
        out,
        r#"{{"name":{},"payload":["#,
        escape_json_str(&variant.name)
    );
    write_str_iter(out, variant.payload.iter().map(String::as_str));
    out.push_str(r#"],"span":"#);
    write_span_json(out, &variant.span);
    out.push('}');
}

fn write_pub_fn_json(out: &mut String, func: &FnAudit) {
    out.push_str(r#"{"doc":"#);
    write_opt_str(out, func.doc.as_deref());
    let _ = write!(out, r#","name":{},"owner":"#, escape_json_str(&func.name));
    write_opt_str(out, func.owner.as_deref());
    out.push_str(r#","impl_trait":"#);
    write_opt_str(out, func.impl_trait.as_deref());
    out.push_str(r#","generics":["#);
    write_str_iter(out, func.generics.iter().map(String::as_str));
    let _ = write!(out, r#"],"is_pub":{},"params":["#, bool_str(func.is_pub));
    write_json_array(out, &func.params, write_param_json);
    let _ = write!(
        out,
        r#"],"ret_ty":{},"declared_errors":["#,
        escape_json_str(&func.ret_ty)
    );
    write_str_iter(out, func.declared_errors.iter().map(String::as_str));
    out.push_str(r#"],"inferred_errors":["#);
    write_str_iter(out, func.inferred_errors.iter().map(String::as_str));
    out.push_str(r#"],"declared_uses":["#);
    write_str_iter(out, func.declared_uses.iter().map(String::as_str));
    out.push_str(r#"],"expanded_uses":["#);
    write_str_iter(out, func.expanded_uses.iter().map(String::as_str));
    let _ = write!(
        out,
        r#"],"alloc":{},"suspends":{},"has_unsafe":{},"contract":"#,
        bool_str(func.alloc),
        bool_str(func.suspends),
        bool_str(func.has_unsafe)
    );
    match &func.contract {
        Some(contract) => write_contract_json(out, contract),
        None => out.push_str("null"),
    }
    out.push_str(r#","verification":"#);
    write_verification_json(out, &func.verification);
    out.push_str(r#","span":"#);
    write_span_json(out, &func.span);
    out.push('}');
}

fn write_param_json(out: &mut String, param: &ParamAudit) {
    let _ = write!(
        out,
        r#"{{"mode":{},"name":{},"ty":{},"is_self":{}}}"#,
        escape_json_str(param_mode_str(param.mode)),
        escape_json_str(&param.name),
        escape_json_str(&param.ty),
        bool_str(param.is_self)
    );
}

fn write_contract_json(out: &mut String, contract: &ContractAudit) {
    out.push_str(r#"{"requires":["#);
    write_str_iter(out, contract.requires.iter().map(String::as_str));
    out.push_str(r#"],"ensures":["#);
    write_str_iter(out, contract.ensures.iter().map(String::as_str));
    out.push_str(r#"],"onfails":["#);
    write_str_iter(out, contract.onfails.iter().map(String::as_str));
    out.push_str(r#"],"span":"#);
    write_span_json(out, &contract.span);
    out.push('}');
}

fn write_verification_json(out: &mut String, ver: &VerificationStatus) {
    out.push_str(r#"{"tier2_passed":"#);
    match ver.tier2_passed {
        Some(b) => out.push_str(bool_str(b)),
        None => out.push_str("null"),
    }
    out.push_str(r#","kill_rate_pct":"#);
    match ver.kill_rate_pct {
        Some(pct) => {
            let _ = write!(out, "{pct}");
        }
        None => out.push_str("null"),
    }
    let _ = write!(
        out,
        r#","tier3_status":{}}}"#,
        escape_json_str(&ver.tier3_status)
    );
}

fn write_private_fn_json(out: &mut String, pf: &PrivateFnAudit) {
    let _ = write!(out, r#"{{"name":{},"owner":"#, escape_json_str(&pf.name));
    write_opt_str(out, pf.owner.as_deref());
    out.push_str(r#","inferred_uses":["#);
    write_str_iter(out, pf.inferred_uses.iter().map(String::as_str));
    let _ = write!(
        out,
        r#"],"alloc":{},"suspends":{},"has_unsafe":{},"span":"#,
        bool_str(pf.alloc),
        bool_str(pf.suspends),
        bool_str(pf.has_unsafe)
    );
    write_span_json(out, &pf.span);
    out.push('}');
}

fn write_cap_binding_json(out: &mut String, binding: &CapBindingAudit) {
    let _ = write!(
        out,
        r#"{{"enclosing_fn":{},"cap_name":{},"impl_ty":{},"is_inout":{},"digested_caps":["#,
        escape_json_str(&binding.enclosing_fn),
        escape_json_str(&binding.cap_name),
        escape_json_str(&binding.impl_ty),
        bool_str(binding.is_inout)
    );
    write_str_iter(out, binding.digested_caps.iter().map(String::as_str));
    out.push_str(r#"],"span":"#);
    write_span_json(out, &binding.span);
    out.push('}');
}

fn write_unsafe_item_json(out: &mut String, item: &UnsafeItemAudit) {
    let _ = write!(
        out,
        r#"{{"kind":{},"enclosing_fn":"#,
        escape_json_str(item.kind.as_str())
    );
    write_opt_str(out, item.enclosing_fn.as_deref());
    let _ = write!(
        out,
        r#","detail":{},"span":"#,
        escape_json_str(&item.detail)
    );
    write_span_json(out, &item.span);
    out.push('}');
}

fn write_unique_discard_json(out: &mut String, discard: &UniqueDiscardAudit) {
    let _ = write!(
        out,
        r#"{{"type_name":{},"custom_discard":{},"discard_caps":["#,
        escape_json_str(&discard.type_name),
        bool_str(discard.custom_discard)
    );
    write_str_iter(out, discard.discard_caps.iter().map(String::as_str));
    out.push_str(r#"],"drop_order":["#);
    write_str_iter(out, discard.drop_order.iter().map(String::as_str));
    out.push_str(r#"],"span":"#);
    write_span_json(out, &discard.span);
    out.push('}');
}

fn write_span_json(out: &mut String, span: &Span) {
    let _ = write!(
        out,
        r#"{{"file":{},"start":{},"end":{}}}"#,
        escape_json_str(&span.file),
        span.start,
        span.end
    );
}

fn write_opt_str(out: &mut String, val: Option<&str>) {
    match val {
        Some(s) => out.push_str(&escape_json_str(s)),
        None => out.push_str("null"),
    }
}

fn write_str_iter<'a>(out: &mut String, items: impl IntoIterator<Item = &'a str>) {
    for (idx, item) in items.into_iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(&escape_json_str(item));
    }
}

fn write_json_array<T>(out: &mut String, items: &[T], write_item: impl Fn(&mut String, &T)) {
    for (idx, item) in items.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        write_item(out, item);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(file: &str, start: usize, end: usize) -> Span {
        Span::new(file, start, end)
    }

    #[test]
    fn renders_multiline_doc_without_trailing_space_and_normalized_clauses() {
        let report = AuditReport {
            ok: true,
            elapsed_ms: 1,
            diagnostics: vec![],
            modules: vec![ModuleAudit {
                module: "norm.faro".into(),
                types: vec![TypeAudit {
                    doc: Some("Bounds type.\n\nMust remain ordered.".into()),
                    kind: TypeKind::Struct,
                    name: "Bounds".into(),
                    generics: vec![],
                    value_form: ValueForm::Trivial,
                    sendable: true,
                    fields: vec![
                        FieldAudit {
                            is_pub: true,
                            name: "lo".into(),
                            ty: "u64".into(),
                            cross_module_readonly: true,
                            span: span("norm.faro", 0, 10),
                        },
                        FieldAudit {
                            is_pub: true,
                            name: "hi".into(),
                            ty: "u64".into(),
                            cross_module_readonly: true,
                            span: span("norm.faro", 11, 20),
                        },
                    ],
                    variants: vec![],
                    invariants: vec![
                        "(\n        lo <= hi\n        && hi <= 1000\n    )".into(),
                        "lo >= 0 &&\n        hi >= lo".into(),
                    ],
                    alias_target: None,
                    span: span("norm.faro", 0, 50),
                }],
                pub_fns: vec![
                    FnAudit {
                        doc: Some("Checks key.\n\nReturns index.".into()),
                        name: "find_in_impl".into(),
                        owner: Some("Bounds".into()),
                        impl_trait: None,
                        generics: vec![],
                        is_pub: true,
                        params: vec![ParamAudit {
                            mode: ParamMode::Borrow,
                            name: "self".into(),
                            ty: "Self".into(),
                            is_self: true,
                        }],
                        ret_ty: "Option<u64>".into(),
                        declared_errors: BTreeSet::from(["BoundsErr".into()]),
                        inferred_errors: BTreeSet::new(),
                        declared_uses: vec![],
                        expanded_uses: BTreeSet::new(),
                        alloc: false,
                        suspends: false,
                        has_unsafe: false,
                        contract: Some(ContractAudit {
                            requires: vec![],
                            ensures: vec![
                                "match result {\n            Some(i) => i >= self.lo,\n            None    => true,\n        }"
                                    .into(),
                            ],
                            onfails: vec![],
                            span: span("norm.faro", 60, 120),
                        }),
                        verification: VerificationStatus {
                            tier2_passed: Some(true),
                            kill_rate_pct: Some(88),
                            tier3_status: "enabled (@verify)".into(),
                        },
                        span: span("norm.faro", 51, 130),
                    },
                    FnAudit {
                        doc: None,
                        name: "failing_tier2".into(),
                        owner: None,
                        impl_trait: None,
                        generics: vec![],
                        is_pub: true,
                        params: vec![],
                        ret_ty: "()".into(),
                        declared_errors: BTreeSet::new(),
                        inferred_errors: BTreeSet::new(),
                        declared_uses: vec![],
                        expanded_uses: BTreeSet::new(),
                        alloc: false,
                        suspends: false,
                        has_unsafe: false,
                        contract: None,
                        verification: VerificationStatus {
                            tier2_passed: Some(false),
                            kill_rate_pct: Some(40),
                            tier3_status: "not_enabled".into(),
                        },
                        span: span("norm.faro", 131, 150),
                    },
                ],
                private_fns: vec![],
                cap_bindings: vec![],
                unsafe_items: vec![],
                unique_discards: vec![],
            }],
        };

        let text = report.to_text(false);
        assert!(text.contains("/// Bounds type.\n///\n/// Must remain ordered.\n"));
        assert!(text.contains("/// Checks key.\n///\n/// Returns index.\n"));
        assert!(!text.contains("/// \n"));
        assert!(text.contains("  invariant (\n      lo <= hi\n      && hi <= 1000\n  )\n"));
        assert!(text.contains("  invariant lo >= 0 &&\n    hi >= lo\n"));
        assert!(text.contains(
            "  contract\n    ensure match result {\n        Some(i) => i >= self.lo,\n        None    => true,\n    }\n"
        ));
        assert!(text.contains("  errors (inferred): none\n"));
        assert!(text
            .contains("  verification: Tier 2 passed · kill rate 88% · Tier 3: enabled (@verify)"));
        assert!(
            text.contains("  verification: Tier 2 failed · kill rate 40% · Tier 3: not_enabled")
        );
    }

    #[test]
    fn avoids_leading_blank_line_when_types_and_pub_fns_are_empty() {
        let report = AuditReport {
            ok: true,
            elapsed_ms: 0,
            diagnostics: vec![],
            modules: vec![ModuleAudit {
                module: "priv_only.faro".into(),
                types: vec![],
                pub_fns: vec![],
                private_fns: vec![PrivateFnAudit {
                    name: "helper".into(),
                    owner: None,
                    inferred_uses: BTreeSet::from(["Clock".into()]),
                    alloc: false,
                    suspends: false,
                    has_unsafe: false,
                    span: span("priv_only.faro", 0, 20),
                }],
                cap_bindings: vec![],
                unsafe_items: vec![UnsafeItemAudit {
                    kind: UnsafeKind::StaticMut,
                    enclosing_fn: None,
                    detail: "static mut FLAG: bool".into(),
                    span: span("priv_only.faro", 21, 40),
                }],
                unique_discards: vec![],
            }],
        };

        let text = report.to_text(false);
        assert_eq!(
            text,
            "=== module: priv_only.faro ===\nprivate fns: 1 (use --show-private to expand)\n\nunsafe inventory:\n  [static_mut] <module>: static mut FLAG: bool   (priv_only.faro:21..40)\n"
        );
    }
}

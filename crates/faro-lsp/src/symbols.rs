use faro_diag::Span;
use faro_syntax::ast::{
    Block, CapBody, CapDecl, ConstDecl, Contract, ContractClause, EnumDecl, FnDecl, FnSig,
    GenericParam, ImplDecl, Item, ItemKind, ModDecl, Param, ParamMode, Pattern, PatternKind,
    StaticDecl, Stmt, StmtKind, StructDecl, StructMember, StructMod, TraitDecl, TypeAliasDecl,
};

#[derive(Debug, Clone)]
pub struct IdentifierAtCursor {
    pub name: String,
    pub qualifier: Option<String>,
    pub offset: usize,
}

fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

/// Extract the identifier at `byte_offset` along with an optional `Qualifier.` prefix.
pub fn identifier_at_offset(source: &str, byte_offset: usize) -> Option<IdentifierAtCursor> {
    let bytes = source.as_bytes();
    if bytes.is_empty() {
        return None;
    }

    let mut pos = byte_offset.min(bytes.len());
    if pos < bytes.len() && is_ident_continue(bytes[pos]) {
        // Cursor is on an identifier byte.
    } else if pos > 0 && is_ident_continue(bytes[pos - 1]) {
        pos -= 1;
    } else {
        return None;
    }

    let mut start = pos;
    while start > 0 && is_ident_continue(bytes[start - 1]) {
        start -= 1;
    }
    let mut end = pos + 1;
    while end < bytes.len() && is_ident_continue(bytes[end]) {
        end += 1;
    }

    if start >= end || !is_ident_start(bytes[start]) {
        return None;
    }

    let name = source.get(start..end)?.to_string();
    let qualifier = extract_qualifier(source, start);
    Some(IdentifierAtCursor {
        name,
        qualifier,
        offset: byte_offset,
    })
}

fn extract_qualifier(source: &str, ident_start: usize) -> Option<String> {
    let bytes = source.as_bytes();
    let mut i = ident_start;
    while i > 0 && bytes[i - 1].is_ascii_whitespace() {
        i -= 1;
    }
    if i == 0 || bytes[i - 1] != b'.' {
        return None;
    }
    i -= 1;
    while i > 0 && bytes[i - 1].is_ascii_whitespace() {
        i -= 1;
    }
    let q_end = i;
    while i > 0 && is_ident_continue(bytes[i - 1]) {
        i -= 1;
    }
    if i < q_end && is_ident_start(bytes[i]) {
        source.get(i..q_end).map(str::to_string)
    } else {
        None
    }
}

fn source_slice<'a>(source: &'a str, span: &Span) -> &'a str {
    source
        .get(span.start.min(source.len())..span.end.min(source.len()))
        .unwrap_or("")
        .trim()
}

fn format_generics(source: &str, generics: &[GenericParam]) -> String {
    if generics.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = generics
        .iter()
        .map(|g| match g {
            GenericParam::Type { name, bounds, .. } => {
                if bounds.is_empty() {
                    name.clone()
                } else {
                    let b: Vec<&str> = bounds
                        .iter()
                        .map(|tb| source_slice(source, &tb.span))
                        .collect();
                    format!("{name}: {}", b.join(" + "))
                }
            }
            GenericParam::Cap { name, .. } => format!("cap {name}"),
        })
        .collect();
    format!("<{}>", parts.join(", "))
}

fn format_param(source: &str, param: &Param) -> String {
    match param {
        Param::SelfParam { mode, .. } => match mode {
            ParamMode::Borrow => "self".to_string(),
            ParamMode::Inout => "inout self".to_string(),
            ParamMode::Take => "take self".to_string(),
        },
        Param::Named { mode, name, ty, .. } => {
            let prefix = match mode {
                ParamMode::Borrow => "",
                ParamMode::Inout => "inout ",
                ParamMode::Take => "take ",
            };
            format!("{prefix}{name}: {}", source_slice(source, ty.span()))
        }
    }
}

fn format_fn_sig(source: &str, is_pub: bool, sig: &FnSig) -> String {
    let vis = if is_pub { "pub " } else { "" };
    let generics = format_generics(source, &sig.generics);
    let params: Vec<String> = sig.params.iter().map(|p| format_param(source, p)).collect();
    let mut out = format!("{vis}fn {}{generics}({})", sig.name, params.join(", "));
    if let Some(ret) = &sig.ret {
        out.push_str(" -> ");
        out.push_str(source_slice(source, ret.ty.span()));
        if !ret.errors.is_empty() {
            let errs: Vec<String> = ret.errors.iter().map(|e| e.segments.join(".")).collect();
            out.push_str(" ! ");
            out.push_str(&errs.join(" | "));
        }
    }
    if sig.has_uses_clause || !sig.uses.is_empty() {
        let caps: Vec<String> = sig.uses.iter().map(|u| u.segments.join(".")).collect();
        out.push_str(" uses [");
        out.push_str(&caps.join(", "));
        out.push(']');
    }
    out
}

fn format_contract_section(source: &str, contract: Option<&Contract>) -> String {
    let Some(c) = contract else {
        return "- Contract: none".to_string();
    };
    if c.clauses.is_empty() {
        return "- Contract: present".to_string();
    }
    let mut lines = vec![format!(
        "- Contract: present ({} clause(s))",
        c.clauses.len()
    )];
    for clause in &c.clauses {
        match clause {
            ContractClause::Require(expr, _) => {
                lines.push(format!(
                    "  - `require {}`",
                    source_slice(source, &expr.span)
                ));
            }
            ContractClause::Ensure(expr, _) => {
                lines.push(format!("  - `ensure {}`", source_slice(source, &expr.span)));
            }
            ContractClause::Onfail(expr, _) => {
                lines.push(format!("  - `onfail {}`", source_slice(source, &expr.span)));
            }
        }
    }
    lines.join("\n")
}

fn format_uses_line(sig: &FnSig) -> String {
    if sig.uses.is_empty() {
        if sig.has_uses_clause {
            "- Capabilities: `uses []` (pure)".to_string()
        } else {
            "- Capabilities: none (pure)".to_string()
        }
    } else {
        let caps: Vec<String> = sig.uses.iter().map(|u| u.segments.join(".")).collect();
        format!("- Capabilities: `uses [{}]`", caps.join(", "))
    }
}

fn hover_fn(source: &str, is_pub: bool, f: &FnDecl, owner: Option<&str>) -> String {
    let sig = format_fn_sig(source, is_pub, &f.sig);
    let kind_label = match owner {
        Some(recv) => format!("method on `{recv}`"),
        None => "function".to_string(),
    };
    format!(
        "```faro\n{sig}\n```\n\n- Kind: {kind_label}\n{}\n{}",
        format_uses_line(&f.sig),
        format_contract_section(source, f.contract.as_ref())
    )
}

fn hover_struct(source: &str, is_pub: bool, s: &StructDecl) -> String {
    let vis = if is_pub { "pub " } else { "" };
    let modifier = match s.modifier {
        StructMod::None => "",
        StructMod::Unique => "unique ",
        StructMod::View => "view ",
    };
    let generics = format_generics(source, &s.generics);
    let mut fields = Vec::new();
    let mut invariants = Vec::new();
    for member in &s.members {
        match member {
            StructMember::Field(f) => {
                let fvis = if f.is_pub { "pub " } else { "" };
                fields.push(format!(
                    "    {fvis}{}: {},",
                    f.name,
                    source_slice(source, f.ty.span())
                ));
            }
            StructMember::Invariant(expr, _) => {
                invariants.push(source_slice(source, &expr.span).to_string());
            }
        }
    }
    let body = if fields.is_empty() && invariants.is_empty() {
        "{}".to_string()
    } else {
        let mut lines = fields.clone();
        for inv in &invariants {
            lines.push(format!("    invariant {inv}"));
        }
        format!("{{\n{}\n}}", lines.join("\n"))
    };
    let kind_desc = match s.modifier {
        StructMod::None => "struct",
        StructMod::Unique => "unique struct",
        StructMod::View => "view struct",
    };
    let contract_line = if invariants.is_empty() {
        "- Invariants: none".to_string()
    } else {
        format!("- Invariants: {}", invariants.len())
    };
    format!(
        "```faro\n{vis}{modifier}struct {}{generics} {body}\n```\n\n- Kind: {kind_desc}\n- Fields: {}\n{contract_line}",
        s.name,
        fields.len()
    )
}

fn hover_enum(source: &str, is_pub: bool, e: &EnumDecl) -> String {
    let vis = if is_pub { "pub " } else { "" };
    let generics = format_generics(source, &e.generics);
    let variants: Vec<String> = e
        .variants
        .iter()
        .map(|v| {
            if v.payload.is_empty() {
                format!("    {},", v.name)
            } else {
                let tys: Vec<&str> = v
                    .payload
                    .iter()
                    .map(|t| source_slice(source, t.span()))
                    .collect();
                format!("    {}({}),", v.name, tys.join(", "))
            }
        })
        .collect();
    let body = if variants.is_empty() {
        "{}".to_string()
    } else {
        format!("{{\n{}\n}}", variants.join("\n"))
    };
    format!(
        "```faro\n{vis}enum {}{generics} {body}\n```\n\n- Kind: enum\n- Variants: {}",
        e.name,
        e.variants.len()
    )
}

fn hover_trait(source: &str, is_pub: bool, t: &TraitDecl) -> String {
    let vis = if is_pub { "pub " } else { "" };
    let generics = format_generics(source, &t.generics);
    let methods: Vec<String> = t
        .methods
        .iter()
        .map(|m| format!("    {}", format_fn_sig(source, false, m)))
        .collect();
    let body = if methods.is_empty() {
        "{}".to_string()
    } else {
        format!("{{\n{}\n}}", methods.join("\n"))
    };
    format!(
        "```faro\n{vis}trait {}{generics} {body}\n```\n\n- Kind: trait\n- Methods: {}",
        t.name,
        t.methods.len()
    )
}

fn hover_cap(source: &str, is_pub: bool, c: &CapDecl) -> String {
    let vis = if is_pub { "pub " } else { "" };
    let decl = match &c.body {
        CapBody::Alias(paths) => {
            let names: Vec<String> = paths.iter().map(|p| p.segments.join(".")).collect();
            format!("{vis}cap {} = [{}]", c.name, names.join(", "))
        }
        CapBody::Ops(ops) => {
            if ops.is_empty() {
                format!("{vis}cap {} {{}}", c.name)
            } else {
                let lines: Vec<String> = ops
                    .iter()
                    .map(|op| format!("    {}", format_fn_sig(source, false, op)))
                    .collect();
                format!("{vis}cap {} {{\n{}\n}}", c.name, lines.join("\n"))
            }
        }
    };
    format!("```faro\n{decl}\n```\n\n- Kind: capability (`cap`)")
}

fn hover_type_alias(source: &str, is_pub: bool, ta: &TypeAliasDecl) -> String {
    let vis = if is_pub { "pub " } else { "" };
    let generics = format_generics(source, &ta.generics);
    format!(
        "```faro\n{vis}type {}{generics} = {}\n```\n\n- Kind: type alias",
        ta.name,
        source_slice(source, ta.ty.span())
    )
}

fn hover_const(source: &str, is_pub: bool, c: &ConstDecl) -> String {
    let vis = if is_pub { "pub " } else { "" };
    format!(
        "```faro\n{vis}const {}: {} = {}\n```\n\n- Kind: constant",
        c.name,
        source_slice(source, c.ty.span()),
        source_slice(source, &c.value.span)
    )
}

fn hover_static(source: &str, is_pub: bool, s: &StaticDecl) -> String {
    let vis = if is_pub { "pub " } else { "" };
    let mut_kw = if s.is_mut { "mut " } else { "" };
    format!(
        "```faro\n{vis}static {mut_kw}{}: {} = {}\n```\n\n- Kind: static",
        s.name,
        source_slice(source, s.ty.span()),
        source_slice(source, &s.value.span)
    )
}

fn hover_mod(is_pub: bool, m: &ModDecl) -> String {
    let vis = if is_pub { "pub " } else { "" };
    format!("```faro\n{vis}mod {}\n```\n\n- Kind: module", m.name)
}

fn impl_target_name(source: &str, imp: &ImplDecl) -> String {
    let ty = imp.for_type.as_ref().unwrap_or(&imp.target_or_trait);
    let raw = source_slice(source, ty.span());
    raw.split('<').next().unwrap_or(raw).trim().to_string()
}

/// Find hover markdown for the symbol under `byte_offset` in `source`.
pub fn hover_markdown(file_name: &str, source: &str, byte_offset: usize) -> Option<String> {
    let ident = identifier_at_offset(source, byte_offset)?;
    let parsed = faro_syntax::parse_file(file_name, source);

    if let Some(ref qualifier) = ident.qualifier {
        if let Some(md) =
            find_qualified_method_hover(source, &parsed.file.items, qualifier, &ident.name)
        {
            return Some(md);
        }
    }

    if let Some(md) = find_item_hover(source, &parsed.file.items, &ident.name) {
        return Some(md);
    }

    find_any_method_hover(source, &parsed.file.items, &ident.name)
}

fn find_qualified_method_hover(
    source: &str,
    items: &[Item],
    qualifier: &str,
    method_name: &str,
) -> Option<String> {
    for item in items {
        match &item.kind {
            ItemKind::Impl(imp) => {
                let recv = impl_target_name(source, imp);
                if recv == qualifier {
                    for m in &imp.methods {
                        if m.func.sig.name == method_name {
                            return Some(hover_fn(source, m.is_pub, &m.func, Some(&recv)));
                        }
                    }
                }
            }
            ItemKind::Mod(m) => {
                if let Some(sub) = &m.items {
                    if m.name == qualifier {
                        if let Some(md) = find_item_hover(source, sub, method_name) {
                            return Some(md);
                        }
                    }
                    if let Some(md) =
                        find_qualified_method_hover(source, sub, qualifier, method_name)
                    {
                        return Some(md);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

fn find_item_hover(source: &str, items: &[Item], name: &str) -> Option<String> {
    for item in items {
        match &item.kind {
            ItemKind::Fn(f) if f.sig.name == name => {
                return Some(hover_fn(source, item.is_pub, f, None));
            }
            ItemKind::Struct(s) if s.name == name => {
                return Some(hover_struct(source, item.is_pub, s));
            }
            ItemKind::Enum(e) if e.name == name => {
                return Some(hover_enum(source, item.is_pub, e));
            }
            ItemKind::Trait(t) if t.name == name => {
                return Some(hover_trait(source, item.is_pub, t));
            }
            ItemKind::Cap(c) if c.name == name => {
                return Some(hover_cap(source, item.is_pub, c));
            }
            ItemKind::TypeAlias(ta) if ta.name == name => {
                return Some(hover_type_alias(source, item.is_pub, ta));
            }
            ItemKind::Const(c) if c.name == name => {
                return Some(hover_const(source, item.is_pub, c));
            }
            ItemKind::Static(s) if s.name == name => {
                return Some(hover_static(source, item.is_pub, s));
            }
            ItemKind::Mod(m) => {
                if m.name == name {
                    return Some(hover_mod(item.is_pub, m));
                }
                if let Some(sub) = &m.items {
                    if let Some(md) = find_item_hover(source, sub, name) {
                        return Some(md);
                    }
                }
            }
            ItemKind::Extern(ext) => {
                for sig in &ext.sigs {
                    if sig.name == name {
                        let rendered = format_fn_sig(source, item.is_pub, sig);
                        return Some(format!(
                            "```faro\n{rendered}\n```\n\n- Kind: extern function (`{}`)",
                            ext.abi.trim_matches('"')
                        ));
                    }
                }
            }
            _ => {}
        }
    }
    None
}

fn find_any_method_hover(source: &str, items: &[Item], method_name: &str) -> Option<String> {
    for item in items {
        match &item.kind {
            ItemKind::Impl(imp) => {
                let recv = impl_target_name(source, imp);
                for m in &imp.methods {
                    if m.func.sig.name == method_name {
                        return Some(hover_fn(source, m.is_pub, &m.func, Some(&recv)));
                    }
                }
            }
            ItemKind::Mod(m) => {
                if let Some(sub) = &m.items {
                    if let Some(md) = find_any_method_hover(source, sub, method_name) {
                        return Some(md);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

/// Locate the declaration `Span` for the identifier under `byte_offset`.
pub fn find_definition_span(file_name: &str, source: &str, byte_offset: usize) -> Option<Span> {
    let ident = identifier_at_offset(source, byte_offset)?;
    let parsed = faro_syntax::parse_file(file_name, source);

    if let Some(ref qualifier) = ident.qualifier {
        if let Some(span) =
            find_qualified_method_span(source, &parsed.file.items, qualifier, &ident.name)
        {
            return Some(span);
        }
    } else if let Some(span) =
        find_local_definition_span(&parsed.file.items, &ident.name, ident.offset)
    {
        return Some(span);
    }

    if let Some(span) = find_item_span(&parsed.file.items, &ident.name) {
        return Some(span);
    }

    find_any_method_span(&parsed.file.items, &ident.name)
}

fn span_contains(span: &Span, offset: usize) -> bool {
    offset >= span.start && offset <= span.end
}

fn pattern_matches_name(pattern: &Pattern, name: &str) -> Option<Span> {
    match &pattern.kind {
        PatternKind::Ident(n) if n == name => Some(pattern.span.clone()),
        PatternKind::Tuple(elems) => elems.iter().find_map(|p| pattern_matches_name(p, name)),
        PatternKind::Call { args, .. } => args.iter().find_map(|p| pattern_matches_name(p, name)),
        _ => None,
    }
}

fn find_local_in_block(block: &Block, name: &str, cursor: usize) -> Option<Span> {
    if !span_contains(&block.span, cursor) {
        return None;
    }
    let mut latest: Option<Span> = None;
    for stmt in &block.stmts {
        if stmt.span.start > cursor {
            break;
        }
        if span_contains(&stmt.span, cursor) {
            if let Some(nested) = find_local_in_stmt(stmt, name, cursor) {
                return Some(nested);
            }
        }
        if let StmtKind::Let { pattern, .. } = &stmt.kind {
            if let Some(sp) = pattern_matches_name(pattern, name) {
                latest = Some(sp);
            }
        }
    }
    latest
}

fn find_local_in_stmt(stmt: &Stmt, name: &str, cursor: usize) -> Option<Span> {
    match &stmt.kind {
        StmtKind::While { body, .. } => find_local_in_block(body, name, cursor),
        StmtKind::For { pattern, body, .. } => {
            if let Some(nested) = find_local_in_block(body, name, cursor) {
                return Some(nested);
            }
            if span_contains(&body.span, cursor) {
                return pattern_matches_name(pattern, name);
            }
            None
        }
        StmtKind::With { body, .. } => find_local_in_block(body, name, cursor),
        StmtKind::Expr(expr) => find_local_in_expr(expr, name, cursor),
        _ => None,
    }
}

fn find_local_in_expr(expr: &faro_syntax::ast::Expr, name: &str, cursor: usize) -> Option<Span> {
    if !span_contains(&expr.span, cursor) {
        return None;
    }
    match &expr.kind {
        faro_syntax::ast::ExprKind::If {
            then_block,
            else_branch,
            ..
        } => {
            if let Some(sp) = find_local_in_block(then_block, name, cursor) {
                return Some(sp);
            }
            if let Some(eb) = else_branch {
                return find_local_in_expr(eb, name, cursor);
            }
            None
        }
        faro_syntax::ast::ExprKind::Block(b)
        | faro_syntax::ast::ExprKind::Unsafe(b)
        | faro_syntax::ast::ExprKind::Comptime(b) => find_local_in_block(b, name, cursor),
        faro_syntax::ast::ExprKind::Closure { params, body } => {
            if span_contains(&body.span, cursor) {
                if let Some(sp) = find_local_in_expr(body, name, cursor) {
                    return Some(sp);
                }
                for p in params {
                    if p.name == name {
                        return Some(p.span.clone());
                    }
                }
            }
            None
        }
        _ => None,
    }
}

fn find_local_in_fn(func: &FnDecl, name: &str, cursor: usize) -> Option<Span> {
    if !span_contains(&func.span, cursor) {
        return None;
    }
    // Do not resolve the function's own name in its signature to a parameter.
    if func.sig.name == name && span_contains(&func.sig.span, cursor) {
        return None;
    }
    if let Some(sp) = find_local_in_block(&func.body, name, cursor) {
        return Some(sp);
    }
    for param in &func.sig.params {
        if let Param::Named {
            name: pname, span, ..
        } = param
        {
            if pname == name {
                return Some(span.clone());
            }
        }
    }
    None
}

fn find_local_definition_span(items: &[Item], name: &str, cursor: usize) -> Option<Span> {
    for item in items {
        if !span_contains(&item.span, cursor) {
            continue;
        }
        match &item.kind {
            ItemKind::Fn(f) => return find_local_in_fn(f, name, cursor),
            ItemKind::Impl(imp) => {
                for m in &imp.methods {
                    if let Some(sp) = find_local_in_fn(&m.func, name, cursor) {
                        return Some(sp);
                    }
                }
            }
            ItemKind::Mod(m) => {
                if let Some(sub) = &m.items {
                    if let Some(sp) = find_local_definition_span(sub, name, cursor) {
                        return Some(sp);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

fn find_qualified_method_span(
    source: &str,
    items: &[Item],
    qualifier: &str,
    method_name: &str,
) -> Option<Span> {
    for item in items {
        match &item.kind {
            ItemKind::Impl(imp) => {
                if impl_target_name(source, imp) == qualifier {
                    for m in &imp.methods {
                        if m.func.sig.name == method_name {
                            return Some(m.func.span.clone());
                        }
                    }
                }
            }
            ItemKind::Mod(m) => {
                if let Some(sub) = &m.items {
                    if m.name == qualifier {
                        if let Some(sp) = find_item_span(sub, method_name) {
                            return Some(sp);
                        }
                    }
                    if let Some(sp) =
                        find_qualified_method_span(source, sub, qualifier, method_name)
                    {
                        return Some(sp);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

fn find_item_span(items: &[Item], name: &str) -> Option<Span> {
    for item in items {
        match &item.kind {
            ItemKind::Fn(f) if f.sig.name == name => return Some(item.span.clone()),
            ItemKind::Struct(s) if s.name == name => return Some(item.span.clone()),
            ItemKind::Enum(e) if e.name == name => return Some(item.span.clone()),
            ItemKind::Trait(t) if t.name == name => return Some(item.span.clone()),
            ItemKind::Cap(c) if c.name == name => return Some(item.span.clone()),
            ItemKind::TypeAlias(ta) if ta.name == name => return Some(item.span.clone()),
            ItemKind::Const(c) if c.name == name => return Some(item.span.clone()),
            ItemKind::Static(s) if s.name == name => return Some(item.span.clone()),
            ItemKind::Mod(m) => {
                if m.name == name {
                    return Some(item.span.clone());
                }
                if let Some(sub) = &m.items {
                    if let Some(sp) = find_item_span(sub, name) {
                        return Some(sp);
                    }
                }
            }
            ItemKind::Extern(ext) => {
                for sig in &ext.sigs {
                    if sig.name == name {
                        return Some(sig.span.clone());
                    }
                }
            }
            _ => {}
        }
    }
    None
}

fn find_any_method_span(items: &[Item], method_name: &str) -> Option<Span> {
    for item in items {
        match &item.kind {
            ItemKind::Impl(imp) => {
                for m in &imp.methods {
                    if m.func.sig.name == method_name {
                        return Some(m.func.span.clone());
                    }
                }
            }
            ItemKind::Mod(m) => {
                if let Some(sub) = &m.items {
                    if let Some(sp) = find_any_method_span(sub, method_name) {
                        return Some(sp);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

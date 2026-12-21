use crate::symbols::SymbolTable;
use crate::ty::{PrimTy, Ty, TypeProperties, ValueForm};
use faro_diag::{Diagnostic, JsonValue, Span};
use faro_syntax::ast::StructMod;
use std::collections::{HashMap, HashSet};

fn combine_forms(a: ValueForm, b: ValueForm) -> ValueForm {
    use ValueForm::*;
    match (a, b) {
        (Unique, _) | (_, Unique) => Unique,
        (View, _) | (_, View) => View,
        (Owned, _) | (_, Owned) => Owned,
        (Shared, _) | (_, Shared) => Shared,
        (Trivial, Trivial) => Trivial,
    }
}

fn trivial_props() -> TypeProperties {
    TypeProperties {
        form: ValueForm::Trivial,
        sendable: true,
        deeply_immutable: true,
        structural_eq: true,
    }
}

pub fn classify_ty(ty: &Ty, symbols: &SymbolTable) -> TypeProperties {
    let mut visiting = HashSet::new();
    classify_rec(ty, symbols, &mut visiting)
}

fn classify_rec(ty: &Ty, symbols: &SymbolTable, visiting: &mut HashSet<String>) -> TypeProperties {
    match ty {
        Ty::Error | Ty::IntVar | Ty::StrLit | Ty::Range(_) => trivial_props(),
        Ty::ErrorUnion(errs) => {
            let mut acc = trivial_props();
            for ename in errs {
                let ep = classify_rec(
                    &Ty::Named {
                        name: ename.clone(),
                        args: vec![],
                    },
                    symbols,
                    visiting,
                );
                acc.form = combine_forms(acc.form, ep.form);
                acc.sendable &= ep.sendable;
                acc.deeply_immutable &= ep.deeply_immutable;
                acc.structural_eq &= ep.structural_eq;
            }
            acc
        }
        Ty::FloatVar => TypeProperties {
            form: ValueForm::Trivial,
            sendable: true,
            deeply_immutable: true,
            structural_eq: false,
        },
        Ty::TypeParam(_) => TypeProperties {
            form: ValueForm::Owned,
            sendable: true,
            deeply_immutable: true,
            structural_eq: true,
        },
        Ty::Prim(p) => match p {
            PrimTy::Str => TypeProperties {
                form: ValueForm::View,
                sendable: true,
                deeply_immutable: true,
                structural_eq: true,
            },
            PrimTy::String => TypeProperties {
                form: ValueForm::Shared,
                sendable: true,
                deeply_immutable: true,
                structural_eq: true,
            },
            PrimTy::F32 | PrimTy::F64 => TypeProperties {
                form: ValueForm::Trivial,
                sendable: true,
                deeply_immutable: true,
                structural_eq: false,
            },
            _ => trivial_props(),
        },
        Ty::Tuple(elems) => {
            let mut acc = trivial_props();
            for e in elems {
                let p = classify_rec(e, symbols, visiting);
                acc.form = combine_forms(acc.form, p.form);
                acc.sendable &= p.sendable;
                acc.deeply_immutable &= p.deeply_immutable;
                acc.structural_eq &= p.structural_eq;
            }
            acc
        }
        Ty::Array(elem, _) => classify_rec(elem, symbols, visiting),
        Ty::Fn { .. } => TypeProperties {
            form: ValueForm::Shared,
            sendable: true,
            deeply_immutable: true,
            structural_eq: false,
        },
        Ty::Named { name, args } => {
            // Built-in generic primitives with fixed value-form semantics (§4.1, §4.6, §7.3)
            match name.as_str() {
                "String" => {
                    return classify_rec(&Ty::Prim(PrimTy::String), symbols, visiting);
                }
                "str" => {
                    return classify_rec(&Ty::Prim(PrimTy::Str), symbols, visiting);
                }
                "StaticSlice" => {
                    let inner = args.first().map(|a| classify_rec(a, symbols, visiting));
                    return TypeProperties {
                        form: ValueForm::Trivial,
                        sendable: inner.is_none_or(|p| p.sendable),
                        deeply_immutable: true,
                        structural_eq: inner.is_none_or(|p| p.structural_eq),
                    };
                }
                "Slice" | "Ref" => {
                    let inner = args.first().map(|a| classify_rec(a, symbols, visiting));
                    return TypeProperties {
                        form: ValueForm::View,
                        sendable: inner.is_none_or(|p| p.sendable),
                        deeply_immutable: false,
                        structural_eq: inner.is_none_or(|p| p.structural_eq),
                    };
                }
                "MutSlice" | "MutRef" => {
                    let inner = args.first().map(|a| classify_rec(a, symbols, visiting));
                    return TypeProperties {
                        form: ValueForm::View,
                        sendable: inner.is_none_or(|p| p.sendable),
                        deeply_immutable: false,
                        structural_eq: false,
                    };
                }
                "Shared" => {
                    let inner = args.first().map(|a| classify_rec(a, symbols, visiting));
                    return TypeProperties {
                        form: ValueForm::Shared,
                        sendable: inner.is_none_or(|p| p.sendable),
                        deeply_immutable: true,
                        structural_eq: inner.is_none_or(|p| p.structural_eq),
                    };
                }
                "Vec" | "Map" | "Store" | "StringBuilder" => {
                    let mut acc = TypeProperties {
                        form: ValueForm::Owned,
                        sendable: true,
                        deeply_immutable: true,
                        structural_eq: true,
                    };
                    for a in args {
                        let p = classify_rec(a, symbols, visiting);
                        acc.form = combine_forms(acc.form, p.form);
                        acc.sendable &= p.sendable;
                        acc.deeply_immutable &= p.deeply_immutable;
                        acc.structural_eq &= p.structural_eq;
                    }
                    return acc;
                }
                "Handle" | "Ptr" | "MutPtr" | "Volatile" => {
                    return trivial_props();
                }
                "Signal" => {
                    return TypeProperties {
                        form: ValueForm::Trivial,
                        sendable: false,
                        deeply_immutable: true,
                        structural_eq: true,
                    };
                }
                "Atomic" => {
                    return TypeProperties {
                        form: ValueForm::Owned,
                        sendable: true,
                        deeply_immutable: false,
                        structural_eq: false,
                    };
                }
                "Mmio" => {
                    return TypeProperties {
                        form: ValueForm::Unique,
                        sendable: true,
                        deeply_immutable: false,
                        structural_eq: false,
                    };
                }
                "View" => {
                    return TypeProperties {
                        form: ValueForm::Shared,
                        sendable: false,
                        deeply_immutable: true,
                        structural_eq: false,
                    };
                }
                _ => {}
            }

            if !visiting.insert(name.clone()) {
                return trivial_props();
            }

            let result = if let Some(s) = symbols.structs.get(name) {
                let mut subst_map = HashMap::new();
                for (tp, arg) in s.type_params.iter().zip(args.iter()) {
                    subst_map.insert(tp.clone(), arg.clone());
                }
                let mut acc = match s.modifier {
                    StructMod::Unique => TypeProperties {
                        form: ValueForm::Unique,
                        sendable: true,
                        deeply_immutable: false,
                        structural_eq: false,
                    },
                    StructMod::View => TypeProperties {
                        form: ValueForm::View,
                        sendable: true,
                        deeply_immutable: false,
                        structural_eq: true,
                    },
                    StructMod::None => trivial_props(),
                };
                for f in &s.fields {
                    let fty = f.ty.subst(&subst_map);
                    let fp = classify_rec(&fty, symbols, visiting);
                    acc.form = combine_forms(acc.form, fp.form);
                    acc.sendable &= fp.sendable;
                    acc.deeply_immutable &= fp.deeply_immutable;
                    acc.structural_eq &= fp.structural_eq;
                }
                if acc.form == ValueForm::Unique {
                    acc.structural_eq = false;
                    acc.deeply_immutable = false;
                }
                acc
            } else if let Some(e) = symbols.enums.get(name) {
                let mut subst_map = HashMap::new();
                for (tp, arg) in e.type_params.iter().zip(args.iter()) {
                    subst_map.insert(tp.clone(), arg.clone());
                }
                let mut acc = trivial_props();
                for payload in e.variants.values() {
                    for pty in payload {
                        let inst = pty.subst(&subst_map);
                        let pp = classify_rec(&inst, symbols, visiting);
                        acc.form = combine_forms(acc.form, pp.form);
                        acc.sendable &= pp.sendable;
                        acc.deeply_immutable &= pp.deeply_immutable;
                        acc.structural_eq &= pp.structural_eq;
                    }
                }
                acc
            } else {
                trivial_props()
            };

            visiting.remove(name);
            result
        }
    }
}

pub fn check_shared_arg(
    inner: &Ty,
    span: &Span,
    symbols: &SymbolTable,
    diags: &mut Vec<Diagnostic>,
) {
    if inner.is_error() {
        return;
    }
    let props = classify_ty(inner, symbols);
    if !props.deeply_immutable || props.form == ValueForm::Unique || props.form == ValueForm::View {
        diags.push(
            Diagnostic::error(
                "E_SHARED_NOT_IMMUTABLE",
                span.clone(),
                format!(
                    "`Shared<{}>` requires a deeply immutable type (no `unique`, `view`, `Atomic`, or locks).",
                    inner.display()
                ),
            )
            .with_context("inner_type", JsonValue::Str(inner.display())),
        );
    }
}

pub fn check_nested_shared(
    ty: &Ty,
    span: &Span,
    symbols: &SymbolTable,
    diags: &mut Vec<Diagnostic>,
) {
    match ty {
        Ty::Named { name, args } => {
            if name == "Shared" {
                if let Some(inner) = args.first() {
                    check_shared_arg(inner, span, symbols, diags);
                }
            }
            for a in args {
                check_nested_shared(a, span, symbols, diags);
            }
        }
        Ty::Tuple(elems) => {
            for e in elems {
                check_nested_shared(e, span, symbols, diags);
            }
        }
        Ty::Array(elem, _) => check_nested_shared(elem, span, symbols, diags),
        Ty::Fn { params, ret, .. } => {
            for (_, p) in params {
                check_nested_shared(p, span, symbols, diags);
            }
            check_nested_shared(&ret.ty, span, symbols, diags);
        }
        Ty::Range(inner) => check_nested_shared(inner, span, symbols, diags),
        _ => {}
    }
}

pub fn check_type_well_formed(
    ty: &Ty,
    span: &Span,
    symbols: &SymbolTable,
    diags: &mut Vec<Diagnostic>,
) {
    match ty {
        Ty::Named { name, args } => {
            if name == "Shared" {
                if let Some(inner) = args.first() {
                    check_shared_arg(inner, span, symbols, diags);
                }
            } else if matches!(name.as_str(), "Vec" | "Store" | "Map") {
                for a in args {
                    if !a.is_error() && classify_ty(a, symbols).form == ValueForm::View {
                        diags.push(
                            Diagnostic::error(
                                "E_VIEW_IN_NON_VIEW",
                                span.clone(),
                                format!(
                                    "Container `{name}` cannot store view type `{}`; use an owned type such as `String`.",
                                    a.display()
                                ),
                            )
                            .with_context("container", JsonValue::Str(name.clone()))
                            .with_context("element_type", JsonValue::Str(a.display())),
                        );
                    }
                }
            }
            for a in args {
                check_type_well_formed(a, span, symbols, diags);
            }
        }
        Ty::Tuple(elems) => {
            for e in elems {
                check_type_well_formed(e, span, symbols, diags);
            }
        }
        Ty::Array(elem, _) => check_type_well_formed(elem, span, symbols, diags),
        Ty::Fn { params, ret, .. } => {
            for (_, p) in params {
                check_type_well_formed(p, span, symbols, diags);
            }
            check_type_well_formed(&ret.ty, span, symbols, diags);
        }
        Ty::Range(inner) => check_type_well_formed(inner, span, symbols, diags),
        _ => {}
    }
}

fn ty_reaches_struct(
    start: &str,
    ty: &Ty,
    symbols: &SymbolTable,
    seen: &mut HashSet<String>,
) -> bool {
    match ty {
        Ty::Tuple(elems) => elems
            .iter()
            .any(|e| ty_reaches_struct(start, e, symbols, seen)),
        Ty::Array(elem, _) => ty_reaches_struct(start, elem, symbols, seen),
        Ty::Named { name, args } => {
            if name == start {
                return true;
            }
            match name.as_str() {
                "Option" => args
                    .iter()
                    .any(|a| ty_reaches_struct(start, a, symbols, seen)),
                "Vec" | "Map" | "Store" | "StringBuilder" | "Shared" | "Handle" | "Signal"
                | "Ptr" | "MutPtr" | "Slice" | "MutSlice" | "Ref" | "MutRef" => false,
                _ => {
                    seen.insert(name.clone()) && check_recursive_struct(start, name, symbols, seen)
                }
            }
        }
        _ => false,
    }
}

fn check_recursive_struct(
    start: &str,
    cur: &str,
    symbols: &SymbolTable,
    seen: &mut HashSet<String>,
) -> bool {
    let Some(s) = symbols.structs.get(cur) else {
        return false;
    };
    s.fields
        .iter()
        .any(|f| ty_reaches_struct(start, &f.ty, symbols, seen))
}

pub fn validate_type_definitions(
    symbols: &SymbolTable,
    diags: &mut Vec<Diagnostic>,
) -> HashMap<String, TypeProperties> {
    let mut out = HashMap::new();

    for (name, s) in &symbols.structs {
        if s.module_id == "<prelude>" {
            out.insert(
                name.clone(),
                classify_ty(
                    &Ty::Named {
                        name: name.clone(),
                        args: vec![],
                    },
                    symbols,
                ),
            );
            continue;
        }

        let mut seen = HashSet::new();
        if check_recursive_struct(name, name, symbols, &mut seen) {
            diags.push(Diagnostic::error(
                "E_RECURSIVE_TYPE",
                s.span.clone(),
                format!("Recursive value struct `{name}` has infinite size; use `Store<T>` + `Handle<T>` or `Shared<T>`."),
            ));
        }

        for f in &s.fields {
            check_type_well_formed(&f.ty, &f.span, symbols, diags);
            let fprops = classify_ty(&f.ty, symbols);
            if fprops.form == ValueForm::View && s.modifier != StructMod::View {
                diags.push(
                    Diagnostic::error(
                        "E_VIEW_IN_NON_VIEW",
                        f.span.clone(),
                        format!(
                            "Non-view struct `{name}` cannot store view field `{}: {}`; change to `String`/`static str` or declare `view struct {name}`.",
                            f.name,
                            f.ty.display()
                        ),
                    )
                    .with_context("struct", JsonValue::Str(name.clone()))
                    .with_context("field", JsonValue::Str(f.name.clone())),
                );
            }
            if fprops.form == ValueForm::Unique && s.modifier != StructMod::Unique {
                diags.push(
                    Diagnostic::error(
                        "E_UNIQUE_IN_NON_UNIQUE",
                        f.span.clone(),
                        format!(
                            "Struct `{name}` contains unique field `{}: {}` and must be declared `unique struct {name}`.",
                            f.name,
                            f.ty.display()
                        ),
                    )
                    .with_context("struct", JsonValue::Str(name.clone()))
                    .with_context("field", JsonValue::Str(f.name.clone())),
                );
            }
        }

        out.insert(
            name.clone(),
            classify_ty(
                &Ty::Named {
                    name: name.clone(),
                    args: vec![],
                },
                symbols,
            ),
        );
    }

    for (name, e) in &symbols.enums {
        if e.module_id != "<prelude>" {
            for payload in e.variants.values() {
                for pty in payload {
                    check_type_well_formed(pty, &e.span, symbols, diags);
                    if !pty.is_error() && classify_ty(pty, symbols).form == ValueForm::View {
                        diags.push(
                            Diagnostic::error(
                                "E_VIEW_IN_NON_VIEW",
                                e.span.clone(),
                                format!(
                                    "Enum `{name}` cannot store view payload `{}`; change to `String`/`static str`.",
                                    pty.display()
                                ),
                            )
                            .with_context("enum", JsonValue::Str(name.clone()))
                            .with_context("payload_type", JsonValue::Str(pty.display())),
                        );
                    }
                }
            }
        }
        out.insert(
            name.clone(),
            classify_ty(
                &Ty::Named {
                    name: name.clone(),
                    args: vec![],
                },
                symbols,
            ),
        );
    }

    for finfo in symbols
        .fns
        .values()
        .chain(symbols.private_fns.values())
        .chain(symbols.methods.values())
        .chain(symbols.trait_impl_methods.values())
        .chain(symbols.mod_fns.values())
    {
        if finfo.module_id == "<prelude>" || finfo.module_id.starts_with("<prelude>::") {
            continue;
        }
        for p in &finfo.params {
            check_type_well_formed(&p.ty, &finfo.span, symbols, diags);
        }
        check_type_well_formed(&finfo.ret.ty, &finfo.span, symbols, diags);
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use faro_syntax::parse_file;

    #[test]
    fn classifies_all_five_value_forms_and_sendable() {
        let src = r#"
pub struct Point { pub x: u64, pub y: u64 }
pub struct User { pub id: u64, pub name: String }
pub struct Bag { pub items: Vec<u64> }
pub unique struct Token { pub id: u64 }
pub view struct Word { pub text: str }
"#;
        let parsed = parse_file("vf.faro", src);
        let mut table = SymbolTable::with_prelude();
        let mut diags = Vec::new();
        table.collect_file("vf.faro", &parsed.file, &mut diags);
        let props = validate_type_definitions(&table, &mut diags);
        assert!(diags.is_empty(), "{diags:?}");

        assert_eq!(props["Point"].form, ValueForm::Trivial);
        assert!(props["Point"].sendable && props["Point"].structural_eq);
        assert_eq!(props["User"].form, ValueForm::Shared);
        assert!(props["User"].sendable && props["User"].deeply_immutable);
        assert_eq!(props["Bag"].form, ValueForm::Owned);
        assert_eq!(props["Token"].form, ValueForm::Unique);
        assert!(!props["Token"].structural_eq);
        assert_eq!(props["Word"].form, ValueForm::View);

        let sig = classify_ty(
            &Ty::Named {
                name: "Signal".into(),
                args: vec![Ty::Prim(PrimTy::I32)],
            },
            &table,
        );
        assert_eq!(sig.form, ValueForm::Trivial);
        assert!(!sig.sendable);

        let opt_word = classify_ty(
            &Ty::Named {
                name: "Option".into(),
                args: vec![Ty::Named {
                    name: "Word".into(),
                    args: vec![],
                }],
            },
            &table,
        );
        assert_eq!(opt_word.form, ValueForm::View);
    }

    #[test]
    fn rejects_view_in_non_view_unique_in_non_unique_and_mutable_in_shared() {
        let src = r#"
pub struct BadCache { key: str }
pub unique struct HandleRes { id: u64 }
pub struct BadWrapper { r: HandleRes }
pub struct BadShared { s: Shared<Atomic<u64>> }
"#;
        let parsed = parse_file("bad_vf.faro", src);
        let mut table = SymbolTable::with_prelude();
        let mut diags = Vec::new();
        table.collect_file("bad_vf.faro", &parsed.file, &mut diags);
        validate_type_definitions(&table, &mut diags);
        let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_VIEW_IN_NON_VIEW"), "{codes:?}");
        assert!(codes.contains(&"E_UNIQUE_IN_NON_UNIQUE"), "{codes:?}");
        assert!(codes.contains(&"E_SHARED_NOT_IMMUTABLE"), "{codes:?}");
    }

    #[test]
    fn rejects_direct_recursive_value_struct() {
        let src = "pub struct Node { next: Node }\n";
        let parsed = parse_file("rec.faro", src);
        let mut table = SymbolTable::with_prelude();
        let mut diags = Vec::new();
        table.collect_file("rec.faro", &parsed.file, &mut diags);
        validate_type_definitions(&table, &mut diags);
        assert!(diags.iter().any(|d| d.code == "E_RECURSIVE_TYPE"));
    }

    #[test]
    fn shared_propagates_sendable_and_float_var_lacks_structural_eq() {
        let table = SymbolTable::with_prelude();
        let shared_sig = classify_ty(
            &Ty::Named {
                name: "Shared".into(),
                args: vec![Ty::Named {
                    name: "Signal".into(),
                    args: vec![Ty::Prim(PrimTy::I32)],
                }],
            },
            &table,
        );
        assert_eq!(shared_sig.form, ValueForm::Shared);
        assert!(!shared_sig.sendable);

        let float_var = classify_ty(&Ty::FloatVar, &table);
        assert_eq!(float_var.form, ValueForm::Trivial);
        assert!(!float_var.structural_eq);
    }

    #[test]
    fn validates_enum_payload_and_fn_range_nested_shared() {
        let src = r#"
pub enum Bad { A(Shared<Atomic<u64>>) }
pub struct FnHolder { cb: fn(Shared<Atomic<u64>>) -> u64 }
"#;
        let parsed = parse_file("bad_enum_shared.faro", src);
        let mut table = SymbolTable::with_prelude();
        let mut diags = Vec::new();
        table.collect_file("bad_enum_shared.faro", &parsed.file, &mut diags);
        validate_type_definitions(&table, &mut diags);
        let shared_errs = diags
            .iter()
            .filter(|d| d.code == "E_SHARED_NOT_IMMUTABLE")
            .count();
        assert_eq!(shared_errs, 2, "{diags:?}");

        let mut range_diags = Vec::new();
        check_nested_shared(
            &Ty::Range(Box::new(Ty::Named {
                name: "Shared".into(),
                args: vec![Ty::Named {
                    name: "Atomic".into(),
                    args: vec![Ty::Prim(PrimTy::U64)],
                }],
            })),
            &Span::new("test.faro", 0, 1),
            &table,
            &mut range_diags,
        );
        assert!(
            range_diags
                .iter()
                .any(|d| d.code == "E_SHARED_NOT_IMMUTABLE"),
            "{range_diags:?}"
        );
    }

    #[test]
    fn detects_indirect_value_recursion_and_allows_heap_indirection() {
        let src = r#"
pub struct Indirect { pair: (u64, Indirect) }
pub struct IndirectArr { items: [IndirectArr; 2] }
pub struct IndirectOpt { next: Option<IndirectOpt> }
pub struct Tree { children: Vec<Tree> }
"#;
        let parsed = parse_file("indirect_rec.faro", src);
        let mut table = SymbolTable::with_prelude();
        let mut diags = Vec::new();
        table.collect_file("indirect_rec.faro", &parsed.file, &mut diags);
        validate_type_definitions(&table, &mut diags);
        let rec_msgs: Vec<&str> = diags
            .iter()
            .filter(|d| d.code == "E_RECURSIVE_TYPE")
            .map(|d| d.message.as_str())
            .collect();
        assert!(
            rec_msgs.iter().any(|m| m.contains("`Indirect`")),
            "{rec_msgs:?}"
        );
        assert!(
            rec_msgs.iter().any(|m| m.contains("`IndirectArr`")),
            "{rec_msgs:?}"
        );
        assert!(
            rec_msgs.iter().any(|m| m.contains("`IndirectOpt`")),
            "{rec_msgs:?}"
        );
        assert!(
            !rec_msgs.iter().any(|m| m.contains("`Tree`")),
            "{rec_msgs:?}"
        );
    }

    #[test]
    fn classifies_builtin_string_and_str_accurately() {
        let table = SymbolTable::with_prelude();
        let mut diags = Vec::new();
        let props = validate_type_definitions(&table, &mut diags);
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(props["String"].form, ValueForm::Shared);
        assert!(props["String"].deeply_immutable);
        assert_eq!(props["str"].form, ValueForm::View);
        assert!(props["str"].deeply_immutable);
    }

    #[test]
    fn rejects_view_in_enum_payload_and_owned_containers() {
        let src = r#"
pub view struct Word { pub text: str }
pub enum BadEnum { Text(str), Wrapped(Word) }
pub struct BadContainers {
    a: Vec<str>,
    b: Store<Word>,
    c: Map<str, u64>,
    d: Map<u64, Word>,
}
"#;
        let parsed = parse_file("bad_enum_containers.faro", src);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let mut table = SymbolTable::with_prelude();
        let mut diags = Vec::new();
        table.collect_file("bad_enum_containers.faro", &parsed.file, &mut diags);
        validate_type_definitions(&table, &mut diags);
        let view_errs = diags
            .iter()
            .filter(|d| d.code == "E_VIEW_IN_NON_VIEW")
            .count();
        assert_eq!(view_errs, 10, "{diags:?}");
    }
}

//! Lowering for hosted Faro builtins (`MirCallee::Builtin`) and per-type `FaroElemOps` descriptors.

use crate::codegen::{
    c_string_literal, c_ty_str, normalize_ty, ret_ty_for_fn_ty, FnEmitCtx, HelperEmitter,
    PreparedCall,
};
use crate::mangle::{mangle_field_name, mangle_ident};
use crate::types::CTypeRegistry;
use faro_diag::Span;
use faro_mir::{LocalId, MirArg, MirConst, MirFn, MirFnId, MirProgram, MirStmt, Operand, Rvalue};
use faro_syntax::ast::ParamMode;
use faro_types::ty::{PrimTy, Ty};
use std::collections::BTreeSet;
use std::fmt::Write as _;

/// Returns `true` if `ty` lowers to `FaroStr`.
fn is_str_ty(ty: &Ty) -> bool {
    matches!(
        ty,
        Ty::Prim(PrimTy::String | PrimTy::Str | PrimTy::StaticStr) | Ty::StrLit
    ) || matches!(ty, Ty::Named { name, .. } if name == "String" || name == "str")
}

/// Returns `true` if `target` is a Faro primitive type name.
fn is_prim_target(target: &str) -> bool {
    matches!(
        target,
        "u8" | "u16"
            | "u32"
            | "u64"
            | "usize"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "isize"
            | "f32"
            | "f64"
            | "bool"
            | "char"
    )
}

fn prim_from_name(name: &str) -> Option<PrimTy> {
    match name {
        "u8" => Some(PrimTy::U8),
        "u16" => Some(PrimTy::U16),
        "u32" => Some(PrimTy::U32),
        "u64" => Some(PrimTy::U64),
        "usize" => Some(PrimTy::Usize),
        "i8" => Some(PrimTy::I8),
        "i16" => Some(PrimTy::I16),
        "i32" => Some(PrimTy::I32),
        "i64" => Some(PrimTy::I64),
        "isize" => Some(PrimTy::Isize),
        "f32" => Some(PrimTy::F32),
        "f64" => Some(PrimTy::F64),
        "bool" => Some(PrimTy::Bool),
        "char" => Some(PrimTy::Char),
        _ => None,
    }
}

/// Returns a canonical, generic-preserving structural key for `ty` suitable for
/// keying/mangling per-type helper descriptors (`FaroElemOps`, `faro_eq_*`, `faro_shared_drop_*`).
pub(crate) fn canonical_elem_type_key(ty: &Ty) -> String {
    match ty {
        Ty::Prim(p) => match p {
            PrimTy::Unit | PrimTy::Never => "unit".to_string(),
            PrimTy::Bool => "bool".to_string(),
            PrimTy::Char => "char".to_string(),
            PrimTy::I8 => "i8".to_string(),
            PrimTy::I16 => "i16".to_string(),
            PrimTy::I32 => "i32".to_string(),
            PrimTy::I64 => "i64".to_string(),
            PrimTy::Isize => "isize".to_string(),
            PrimTy::U8 => "u8".to_string(),
            PrimTy::U16 => "u16".to_string(),
            PrimTy::U32 => "u32".to_string(),
            PrimTy::U64 => "u64".to_string(),
            PrimTy::Usize => "usize".to_string(),
            PrimTy::F32 => "f32".to_string(),
            PrimTy::F64 => "f64".to_string(),
            PrimTy::String | PrimTy::Str | PrimTy::StaticStr => "str".to_string(),
        },
        Ty::IntVar => "i64".to_string(),
        Ty::FloatVar => "f64".to_string(),
        Ty::StrLit => "str".to_string(),
        Ty::Error => "unit".to_string(),
        Ty::TypeParam(tp) => format!("TypeParam<{tp}>"),
        Ty::Range(inner) => format!("Range<{}>", canonical_elem_type_key(inner)),
        Ty::Array(elem, len) => format!("Array<{};{len}>", canonical_elem_type_key(elem)),
        Ty::Tuple(elems) => {
            if elems.is_empty() {
                "unit".to_string()
            } else {
                let parts: Vec<String> = elems.iter().map(canonical_elem_type_key).collect();
                format!("Tuple<{}>", parts.join(","))
            }
        }
        Ty::Fn { params, ret, .. } => {
            let ps: Vec<String> = params
                .iter()
                .map(|(mode, pty)| format!("{mode:?}:{}", canonical_elem_type_key(pty)))
                .collect();
            let errs: Vec<&str> = ret.errors.iter().map(String::as_str).collect();
            format!(
                "Fn({})->{};{}",
                ps.join(","),
                canonical_elem_type_key(&ret.ty),
                errs.join("|")
            )
        }
        Ty::ErrorUnion(errs) => {
            if errs.is_empty() {
                "unit".to_string()
            } else {
                let parts: Vec<&str> = errs.iter().map(String::as_str).collect();
                format!("ErrorUnion<{}>", parts.join("|"))
            }
        }
        Ty::Named { name, args } => {
            if args.is_empty() {
                match name.as_str() {
                    "String" | "str" => "str".to_string(),
                    "Bytes" => "Vec<u8>".to_string(),
                    other => other.to_string(),
                }
            } else {
                let arg_keys: Vec<String> = args.iter().map(canonical_elem_type_key).collect();
                format!("{name}<{}>", arg_keys.join(","))
            }
        }
    }
}

fn is_flat_scalar_for_memcmp(program: &MirProgram, ty: &Ty) -> bool {
    match ty {
        Ty::Prim(p) => matches!(
            p,
            PrimTy::Bool
                | PrimTy::Char
                | PrimTy::I8
                | PrimTy::I16
                | PrimTy::I32
                | PrimTy::I64
                | PrimTy::Isize
                | PrimTy::U8
                | PrimTy::U16
                | PrimTy::U32
                | PrimTy::U64
                | PrimTy::Usize
        ),
        Ty::IntVar => true,
        Ty::Named { name, .. } => {
            if matches!(
                name.as_str(),
                "Ref" | "MutRef" | "Ptr" | "MutPtr" | "AllocErr" | "Ordering" | "IoErr"
            ) {
                return true;
            }
            if let Some(variants) = program.enums.get(name) {
                let payloads = program.enum_payloads.get(name);
                return !variants.iter().any(|v| {
                    payloads
                        .and_then(|p| p.get(v))
                        .is_some_and(|ts| !ts.is_empty())
                });
            }
            false
        }
        _ => false,
    }
}

fn is_unit_ty(ty: &Ty) -> bool {
    matches!(ty, Ty::Prim(PrimTy::Unit | PrimTy::Never) | Ty::Error)
        || matches!(ty, Ty::Tuple(elems) if elems.is_empty())
}

fn can_hash_structurally(program: &MirProgram, ty: &Ty, seen: &mut BTreeSet<String>) -> bool {
    let ty = normalize_ty(ty);
    if is_unit_ty(&ty) || is_str_ty(&ty) || is_flat_scalar_for_memcmp(program, &ty) {
        return true;
    }
    match &ty {
        Ty::Prim(PrimTy::F32 | PrimTy::F64) | Ty::FloatVar => true,
        Ty::Range(inner) => can_hash_structurally(program, inner, seen),
        Ty::Array(elem, _) => can_hash_structurally(program, elem, seen),
        Ty::Tuple(elems) => elems
            .iter()
            .all(|e| can_hash_structurally(program, e, seen)),
        Ty::ErrorUnion(errs) => errs.iter().all(|e| {
            can_hash_structurally(
                program,
                &Ty::Named {
                    name: e.clone(),
                    args: Vec::new(),
                },
                seen,
            )
        }),
        Ty::Named { name, args } => match name.as_str() {
            "Handle" => true,
            "Option" => args
                .first()
                .is_none_or(|inner| can_hash_structurally(program, inner, seen)),
            "Result" => args.iter().all(|a| can_hash_structurally(program, a, seen)),
            _ => {
                if !seen.insert(name.clone()) {
                    return false;
                }
                let ok = if let Some(sdef) = program.structs.get(name) {
                    sdef.fields
                        .iter()
                        .all(|(_, fty)| can_hash_structurally(program, fty, seen))
                } else if let Some(payloads) = program.enum_payloads.get(name) {
                    payloads.values().all(|ptys| {
                        ptys.iter()
                            .all(|pty| can_hash_structurally(program, pty, seen))
                    })
                } else {
                    false
                };
                seen.remove(name);
                ok
            }
        },
        _ => false,
    }
}

fn ensure_hash_mix_helper(helpers: &mut HelperEmitter<'_>) {
    if !helpers.emitted_hash_mix {
        helpers.emitted_hash_mix = true;
        helpers.decls.push_str(
            "FARO_MAYBE_UNUSED static inline uint64_t faro_hash_mix(uint64_t h, const void *data, size_t len) {\n\
             \x20   const uint8_t *bytes = (const uint8_t *)data;\n\
             \x20   for (size_t i = 0u; i < len; i += 1u) {\n\
             \x20       h ^= (uint64_t)bytes[i];\n\
             \x20       h *= UINT64_C(1099511628211);\n\
             \x20   }\n\
             \x20   return h;\n\
             }\n\n",
        );
    }
}

struct HashEmitCtx<'a> {
    program: &'a MirProgram,
    types: &'a CTypeRegistry,
    h_var: &'a str,
    seq: usize,
    out: String,
}

fn emit_hash_expr_stmts(
    ctx: &mut HashEmitCtx<'_>,
    ty: &Ty,
    val_expr: &str,
    indent: &str,
) -> Result<(), String> {
    let ty = normalize_ty(ty);
    let h_var = ctx.h_var;
    if is_unit_ty(&ty) {
        let _ = writeln!(ctx.out, "{indent}(void){val_expr};");
        return Ok(());
    }
    if is_str_ty(&ty) {
        let id = ctx.seq;
        ctx.seq += 1;
        let _ = writeln!(
            ctx.out,
            "{indent}uint64_t _sh_{id} = faro_str_elem_hash(&({val_expr}));\n\
             {indent}{h_var} = faro_hash_mix({h_var}, &_sh_{id}, sizeof(_sh_{id}));"
        );
        return Ok(());
    }
    if is_flat_scalar_for_memcmp(ctx.program, &ty) {
        let id = ctx.seq;
        ctx.seq += 1;
        let c_ty = c_ty_str(ctx.types, &ty)?;
        let _ = writeln!(
            ctx.out,
            "{indent}{c_ty} _hv_{id} = {val_expr};\n\
             {indent}{h_var} = faro_hash_mix({h_var}, &_hv_{id}, sizeof(_hv_{id}));"
        );
        return Ok(());
    }
    match &ty {
        Ty::Prim(PrimTy::F32) => {
            let id = ctx.seq;
            ctx.seq += 1;
            let _ = writeln!(
                ctx.out,
                "{indent}float _fv_{id} = ({val_expr}) == 0.0f ? 0.0f : ({val_expr});\n\
                 {indent}{h_var} = faro_hash_mix({h_var}, &_fv_{id}, sizeof(_fv_{id}));"
            );
        }
        Ty::Prim(PrimTy::F64) | Ty::FloatVar => {
            let id = ctx.seq;
            ctx.seq += 1;
            let _ = writeln!(
                ctx.out,
                "{indent}double _fv_{id} = ({val_expr}) == 0.0 ? 0.0 : ({val_expr});\n\
                 {indent}{h_var} = faro_hash_mix({h_var}, &_fv_{id}, sizeof(_fv_{id}));"
            );
        }
        Ty::Range(inner) => {
            emit_hash_expr_stmts(ctx, inner, &format!("({val_expr}.start)"), indent)?;
            emit_hash_expr_stmts(ctx, inner, &format!("({val_expr}.end)"), indent)?;
        }
        Ty::Array(elem, len) => {
            if *len == 0 {
                let _ = writeln!(ctx.out, "{indent}(void){val_expr};");
            } else {
                let id = ctx.seq;
                ctx.seq += 1;
                let idx = format!("_hi_{id}");
                let _ = writeln!(
                    ctx.out,
                    "{indent}for (size_t {idx} = 0u; {idx} < {len}u; {idx} += 1u) {{"
                );
                emit_hash_expr_stmts(
                    ctx,
                    elem,
                    &format!("({val_expr}.data[{idx}])"),
                    &format!("{indent}    "),
                )?;
                let _ = writeln!(ctx.out, "{indent}}}");
            }
        }
        Ty::Tuple(elems) => {
            for (i, ety) in elems.iter().enumerate() {
                emit_hash_expr_stmts(ctx, ety, &format!("({val_expr}.f{i})"), indent)?;
            }
        }
        Ty::ErrorUnion(errs) => {
            let id = ctx.seq;
            ctx.seq += 1;
            let _ = writeln!(
                ctx.out,
                "{indent}uint32_t _tag_{id} = {val_expr}.tag;\n\
                 {indent}{h_var} = faro_hash_mix({h_var}, &_tag_{id}, sizeof(_tag_{id}));\n\
                 {indent}switch (_tag_{id}) {{"
            );
            for (idx, ename) in errs.iter().enumerate() {
                let e_field = mangle_field_name(ename);
                let ety = Ty::Named {
                    name: ename.clone(),
                    args: Vec::new(),
                };
                let _ = writeln!(ctx.out, "{indent}    case {idx}u:");
                emit_hash_expr_stmts(
                    ctx,
                    &ety,
                    &format!("({val_expr}.u.{e_field})"),
                    &format!("{indent}        "),
                )?;
                let _ = writeln!(ctx.out, "{indent}        break;");
            }
            let _ = writeln!(ctx.out, "{indent}    default: break;\n{indent}}}");
        }
        Ty::Named { name, args } => match name.as_str() {
            "Handle" => {
                let id = ctx.seq;
                ctx.seq += 1;
                let _ = writeln!(
                    ctx.out,
                    "{indent}uint32_t _hidx_{id} = {val_expr}.index;\n\
                     {indent}uint32_t _hgen_{id} = {val_expr}.gen;\n\
                     {indent}{h_var} = faro_hash_mix({h_var}, &_hidx_{id}, sizeof(_hidx_{id}));\n\
                     {indent}{h_var} = faro_hash_mix({h_var}, &_hgen_{id}, sizeof(_hgen_{id}));"
                );
            }
            "Option" => {
                let id = ctx.seq;
                ctx.seq += 1;
                let _ = writeln!(
                    ctx.out,
                    "{indent}uint8_t _some_{id} = {val_expr}.is_some ? 1u : 0u;\n\
                     {indent}{h_var} = faro_hash_mix({h_var}, &_some_{id}, 1u);"
                );
                if let Some(inner) = args.first() {
                    let _ = writeln!(ctx.out, "{indent}if ({val_expr}.is_some) {{");
                    emit_hash_expr_stmts(
                        ctx,
                        inner,
                        &format!("({val_expr}.value)"),
                        &format!("{indent}    "),
                    )?;
                    let _ = writeln!(ctx.out, "{indent}}}");
                }
            }
            "Result" => {
                let id = ctx.seq;
                ctx.seq += 1;
                let _ = writeln!(
                    ctx.out,
                    "{indent}uint8_t _ok_{id} = {val_expr}.is_ok ? 1u : 0u;\n\
                     {indent}{h_var} = faro_hash_mix({h_var}, &_ok_{id}, 1u);"
                );
                if let (Some(ok), Some(err)) = (args.first(), args.get(1)) {
                    let _ = writeln!(ctx.out, "{indent}if ({val_expr}.is_ok) {{");
                    emit_hash_expr_stmts(
                        ctx,
                        ok,
                        &format!("({val_expr}.u.ok)"),
                        &format!("{indent}    "),
                    )?;
                    let _ = writeln!(ctx.out, "{indent}}} else {{");
                    emit_hash_expr_stmts(
                        ctx,
                        err,
                        &format!("({val_expr}.u.err)"),
                        &format!("{indent}    "),
                    )?;
                    let _ = writeln!(ctx.out, "{indent}}}");
                }
            }
            _ => {
                if let Some(sdef) = ctx.program.structs.get(name).cloned() {
                    if sdef.fields.is_empty() {
                        let _ = writeln!(ctx.out, "{indent}(void){val_expr};");
                    } else {
                        for (fname, fty) in &sdef.fields {
                            let cf = mangle_field_name(fname);
                            emit_hash_expr_stmts(ctx, fty, &format!("({val_expr}.{cf})"), indent)?;
                        }
                    }
                } else if let Some(variants) = ctx.program.enums.get(name).cloned() {
                    let payloads = ctx.program.enum_payloads.get(name).cloned();
                    let id = ctx.seq;
                    ctx.seq += 1;
                    let _ = writeln!(
                        ctx.out,
                        "{indent}uint32_t _tag_{id} = {val_expr}.tag;\n\
                         {indent}{h_var} = faro_hash_mix({h_var}, &_tag_{id}, sizeof(_tag_{id}));\n\
                         {indent}switch (_tag_{id}) {{"
                    );
                    for (idx, var) in variants.iter().enumerate() {
                        let Some(ptys) = payloads.as_ref().and_then(|p| p.get(var)) else {
                            continue;
                        };
                        if ptys.is_empty() {
                            continue;
                        }
                        let v_field = mangle_field_name(var);
                        let _ = writeln!(ctx.out, "{indent}    case {idx}u:");
                        for (fidx, pty) in ptys.iter().enumerate() {
                            emit_hash_expr_stmts(
                                ctx,
                                pty,
                                &format!("({val_expr}.u.{v_field}.f{fidx})"),
                                &format!("{indent}        "),
                            )?;
                        }
                        let _ = writeln!(ctx.out, "{indent}        break;");
                    }
                    let _ = writeln!(ctx.out, "{indent}    default: break;\n{indent}}}");
                }
            }
        },
        _ => {}
    }
    Ok(())
}

/// Emits (if not already emitted) and returns the C11 identifier of the `FaroElemOps` descriptor
/// for element/key/value type `ty`.
pub(crate) fn ensure_elem_ops(
    program: &MirProgram,
    helpers: &mut HelperEmitter<'_>,
    ty: &Ty,
) -> Result<String, String> {
    let norm = normalize_ty(ty);
    if is_str_ty(&norm) {
        return Ok("FARO_ELEM_OPS_STR".to_string());
    }

    let c_ty = c_ty_str(helpers.types, &norm)?;
    let cache_key = canonical_elem_type_key(&norm);
    if let Some(existing) = helpers.emitted_elem_ops.get(&cache_key) {
        return Ok(existing.clone());
    }

    let safe_id = mangle_ident(&cache_key);
    let ops_name = format!("faro_elem_ops_{safe_id}");
    helpers.emitted_elem_ops.insert(cache_key, ops_name.clone());

    let dup_ptr = if let Some(dup_fn) = helpers.types.dup_fn_name(&norm) {
        let fn_name = format!("faro_elem_dup_{safe_id}");
        let _ = writeln!(
            helpers.decls,
            "FARO_MAYBE_UNUSED static void {fn_name}(void *dst, const void *src) {{\n\
             \x20   {c_ty} v;\n\
             \x20   memcpy(&v, src, sizeof({c_ty}));\n\
             \x20   v = {dup_fn}(v);\n\
             \x20   memcpy(dst, &v, sizeof({c_ty}));\n\
             }}\n"
        );
        fn_name
    } else {
        "NULL".to_string()
    };

    let drop_ptr = if let Some(drop_fn) = helpers.types.drop_fn_name(&norm) {
        let fn_name = format!("faro_elem_drop_{safe_id}");
        let _ = writeln!(
            helpers.decls,
            "FARO_MAYBE_UNUSED static void {fn_name}(void *elem) {{\n\
             \x20   {c_ty} v;\n\
             \x20   memcpy(&v, elem, sizeof({c_ty}));\n\
             \x20   {drop_fn}(v);\n\
             }}\n"
        );
        fn_name
    } else {
        "NULL".to_string()
    };

    let eq_ptr = if is_flat_scalar_for_memcmp(program, &norm) {
        "NULL".to_string()
    } else if let Ok(eq_expr) = helpers.emit_eq_expr(program, &norm, "va", "vb") {
        let fn_name = format!("faro_elem_eq_{safe_id}");
        let _ = writeln!(
            helpers.decls,
            "FARO_MAYBE_UNUSED static bool {fn_name}(const void *a, const void *b) {{\n\
             \x20   {c_ty} va;\n\
             \x20   {c_ty} vb;\n\
             \x20   memcpy(&va, a, sizeof({c_ty}));\n\
             \x20   memcpy(&vb, b, sizeof({c_ty}));\n\
             \x20   return {eq_expr};\n\
             }}\n"
        );
        fn_name
    } else {
        "NULL".to_string()
    };

    let hash_ptr = if is_flat_scalar_for_memcmp(program, &norm) {
        "NULL".to_string()
    } else {
        let mut seen = BTreeSet::new();
        if can_hash_structurally(program, &norm, &mut seen) {
            ensure_hash_mix_helper(helpers);
            let fn_name = format!("faro_elem_hash_{safe_id}");
            let mut hctx = HashEmitCtx {
                program,
                types: helpers.types,
                h_var: "h",
                seq: 0,
                out: String::new(),
            };
            let _ = writeln!(
                hctx.out,
                "    uint64_t h = UINT64_C(14695981039346656037);\n\
                 \x20   {c_ty} v;\n\
                 \x20   memcpy(&v, elem, sizeof({c_ty}));"
            );
            emit_hash_expr_stmts(&mut hctx, &norm, "v", "    ")?;
            hctx.out.push_str("    return h;\n");
            let _ = writeln!(
                helpers.decls,
                "FARO_MAYBE_UNUSED static uint64_t {fn_name}(const void *elem) {{\n{}}}\n",
                hctx.out
            );
            fn_name
        } else {
            "NULL".to_string()
        }
    };

    let mark_mt_ptr = if let Some(mark_mt_fn) = helpers.types.mark_mt_fn_name(&norm) {
        let fn_name = format!("faro_elem_mark_mt_{safe_id}");
        let _ = writeln!(
            helpers.decls,
            "FARO_MAYBE_UNUSED static void {fn_name}(void *elem) {{\n\
             \x20   {c_ty} v;\n\
             \x20   memcpy(&v, elem, sizeof({c_ty}));\n\
             \x20   {mark_mt_fn}(v);\n\
             }}\n"
        );
        fn_name
    } else {
        "NULL".to_string()
    };

    let _ = writeln!(
        helpers.decls,
        "FARO_MAYBE_UNUSED static const FaroElemOps {ops_name} = {{\n\
         \x20   sizeof({c_ty}),\n\
         \x20   {dup_ptr},\n\
         \x20   {drop_ptr},\n\
         \x20   {eq_ptr},\n\
         \x20   {hash_ptr},\n\
         \x20   {mark_mt_ptr}\n\
         }};\n"
    );

    Ok(ops_name)
}

/// Emits (if not already emitted) and returns the `FaroDropFn` for `Shared<T>` payloads, or `"NULL"`.
fn ensure_shared_drop_fn(helpers: &mut HelperEmitter<'_>, inner_ty: &Ty) -> Result<String, String> {
    let norm = normalize_ty(inner_ty);
    let Some(drop_fn) = helpers.types.drop_fn_name(&norm) else {
        return Ok("NULL".to_string());
    };
    let c_ty = c_ty_str(helpers.types, &norm)?;
    let safe_id = mangle_ident(&canonical_elem_type_key(&norm));
    let fn_name = format!("faro_shared_drop_{safe_id}");
    if helpers.emitted_shared_drops.insert(fn_name.clone()) {
        let _ = writeln!(
            helpers.decls,
            "FARO_MAYBE_UNUSED static void {fn_name}(void *payload) {{\n\
             \x20   {c_ty} *p = ({c_ty} *)payload;\n\
             \x20   {drop_fn}(*p);\n\
             }}\n"
        );
    }
    Ok(fn_name)
}

fn lower_inout_ptr_arg(
    ctx: &mut FnEmitCtx<'_, '_>,
    arg: &MirArg,
    span: &Span,
    out: &mut String,
) -> Result<(String, Ty), String> {
    if let Some(inout_place) = &arg.inout_place {
        let (p_expr, p_ty) = ctx.lower_place_expr_cur_mut(inout_place, span, out, "    ")?;
        Ok((format!("(&({p_expr}))"), p_ty))
    } else {
        let arg_ty = normalize_ty(&ctx.resolve_operand_ty_cur(&arg.operand)?);
        let arg_expr = ctx.lower_operand_expr_cur(&arg.operand, None, span, out, "    ")?;
        let c_ty = c_ty_str(ctx.types, &arg_ty)?;
        let tmp = ctx.next_tmp("inout");
        let _ = writeln!(out, "    {c_ty} {tmp} = {arg_expr};");
        Ok((format!("(&{tmp})"), arg_ty))
    }
}

fn named_type_arg(ty: &Ty, idx: usize) -> Option<Ty> {
    match normalize_ty(ty) {
        Ty::Named { args, .. } => args.get(idx).cloned(),
        _ => None,
    }
}

fn is_ref_type(ty: &Ty) -> bool {
    matches!(normalize_ty(ty), Ty::Named { name, .. } if name == "Ref" || name == "MutRef")
}

/// Lowers a `MirCallee::Builtin { target, method }` call to ISO C11.
///
/// Either writes statements storing directly into `dst_expr` and returns `Ok(None)`,
/// or returns `Ok(Some(PreparedCall))` for uniform fallible/result assignment handling.
#[allow(clippy::too_many_arguments)]
pub(crate) fn lower_builtin_call(
    ctx: &mut FnEmitCtx<'_, '_>,
    target: &str,
    method: &str,
    args: &[MirArg],
    dst_expr: &str,
    dst_ty: &Ty,
    call_span: &Span,
    out: &mut String,
) -> Result<Option<PreparedCall>, String> {
    match target {
        "" => lower_global_builtin(ctx, method, args, dst_expr, call_span, out),
        "str" | "String" => lower_str_builtin(ctx, target, method, args, dst_expr, call_span, out),
        "Slice" | "MutSlice" => {
            lower_slice_builtin(ctx, target, method, args, dst_expr, dst_ty, call_span, out)
        }
        "Vec" => {
            if ctx.freestanding {
                return Err(format!(
                    "Vec.{method} requires Alloc and is not available in freestanding mode"
                ));
            }
            lower_vec_builtin(ctx, method, args, dst_expr, dst_ty, call_span, out)
        }
        "StringBuilder" => {
            if ctx.freestanding {
                return Err(format!(
                    "StringBuilder.{method} requires Alloc and is not available in freestanding mode"
                ));
            }
            lower_string_builder_builtin(ctx, method, args, dst_expr, call_span, out)
        }
        "Map" => {
            if ctx.freestanding {
                return Err(format!(
                    "Map.{method} requires Alloc and is not available in freestanding mode"
                ));
            }
            lower_map_builtin(ctx, method, args, dst_expr, dst_ty, call_span, out)
        }
        "Store" => {
            if ctx.freestanding {
                return Err(format!(
                    "Store.{method} requires Alloc and is not available in freestanding mode"
                ));
            }
            lower_store_builtin(ctx, method, args, dst_expr, dst_ty, call_span, out)
        }
        "Shared" => {
            if ctx.freestanding {
                return Err(format!(
                    "Shared.{method} requires Alloc and is not available in freestanding mode"
                ));
            }
            lower_shared_builtin(ctx, method, args, dst_expr, dst_ty, call_span, out)
        }
        "Atomic" => lower_atomic_builtin(ctx, method, args, dst_expr, dst_ty, call_span, out),
        "Volatile" => lower_volatile_builtin(ctx, method, args, dst_expr, dst_ty, call_span, out),
        "extern" => lower_extern_builtin(ctx, method, args, dst_expr, dst_ty, call_span, out),
        "task" => {
            if ctx.freestanding {
                return Err(format!(
                    "task.{method} requires hosted concurrency runtime and is not available in freestanding mode"
                ));
            }
            lower_task_builtin(ctx, method, args, dst_ty, call_span, out)
        }
        "TaskScope" => {
            if ctx.freestanding {
                return Err(format!(
                    "TaskScope.{method} requires hosted concurrency runtime and is not available in freestanding mode"
                ));
            }
            lower_task_scope_builtin(ctx, method, args, dst_expr, call_span, out)
        }
        prim if is_prim_target(prim) => {
            lower_prim_builtin(ctx, prim, method, args, dst_expr, call_span, out)
        }
        _ => Err(format!(
            "builtin `{target}.{method}` is not supported in C11 codegen"
        )),
    }
}

fn lower_global_builtin(
    ctx: &mut FnEmitCtx<'_, '_>,
    method: &str,
    args: &[MirArg],
    dst_expr: &str,
    call_span: &Span,
    out: &mut String,
) -> Result<Option<PreparedCall>, String> {
    let file_lit = c_string_literal(&call_span.file);
    let offset = call_span.start as u32;
    match method {
        "assert" => {
            let cond_arg = args
                .first()
                .ok_or_else(|| "assert() missing condition argument".to_string())?;
            let cond_expr =
                ctx.lower_operand_expr_cur(&cond_arg.operand, None, call_span, out, "    ")?;
            let _ = writeln!(
                out,
                "    if (!({cond_expr})) {{ faro_trap(\"assertion\", \"assertion failed\", {file_lit}, {offset}u); }}"
            );
            let _ = writeln!(out, "    {dst_expr} = ((FaroUnit){{0}});");
            Ok(None)
        }
        "forall" | "exists" => {
            let is_forall = method == "forall";
            let range_arg = args
                .first()
                .ok_or_else(|| format!("{method}() missing range argument"))?;
            let pred_arg = args
                .get(1)
                .ok_or_else(|| format!("{method}() missing predicate argument"))?;
            let range_ty = normalize_ty(&ctx.resolve_operand_ty_cur(&range_arg.operand)?);
            let range_inner = match &range_ty {
                Ty::Range(inner) => (**inner).clone(),
                _ => {
                    return Err(format!(
                        "{method}() expected Range argument, got `{}`",
                        range_ty.display()
                    ));
                }
            };
            let pred_param_ty = match &pred_arg.operand {
                Operand::Const(MirConst::FnRef(cid)) => ctx
                    .program
                    .get_fn(*cid)
                    .and_then(|cf| cf.params.first().map(|p| p.ty.clone()))
                    .unwrap_or_else(|| range_inner.clone()),
                _ => match normalize_ty(&ctx.resolve_operand_ty_cur(&pred_arg.operand)?) {
                    Ty::Fn { params, .. } => params
                        .first()
                        .map(|(_, t)| t.clone())
                        .unwrap_or_else(|| range_inner.clone()),
                    _ => range_inner.clone(),
                },
            };

            let range_expr =
                ctx.lower_operand_expr_cur(&range_arg.operand, None, call_span, out, "    ")?;
            let pred_expr =
                ctx.lower_operand_expr_cur(&pred_arg.operand, None, call_span, out, "    ")?;
            let range_c = c_ty_str(ctx.types, &range_ty)?;
            let idx_c = c_ty_str(ctx.types, &range_inner)?;
            let pred_arg_c = c_ty_str(ctx.types, &pred_param_ty)?;

            let rng_var = ctx.next_tmp("rng");
            let pred_var = ctx.next_tmp("pred");
            let acc_var = ctx.next_tmp("qacc");
            let i_var = ctx.next_tmp("qi");
            let ok_var = ctx.next_tmp("qok");

            let init_val = if is_forall { "true" } else { "false" };
            let break_cond = if is_forall {
                format!("!{ok_var}")
            } else {
                ok_var.clone()
            };
            let break_val = if is_forall { "false" } else { "true" };

            let _ = writeln!(out, "    {range_c} {rng_var} = {range_expr};");
            let _ = writeln!(out, "    FaroClosure {pred_var} = {pred_expr};");
            let _ = writeln!(out, "    bool {acc_var} = {init_val};");
            let _ = writeln!(
                out,
                "    for ({idx_c} {i_var} = {rng_var}.start; {i_var} < {rng_var}.end; {i_var} += 1) {{"
            );
            let cap_sig = ctx.closure_extra_param_sig();
            let cap_arg = ctx.closure_extra_arg();
            let _ = writeln!(
                out,
                "        bool {ok_var} = ((bool (*)(void *, {pred_arg_c}{cap_sig}))({pred_var}.fn_ptr))({pred_var}.env, ({pred_arg_c}){i_var}{cap_arg});"
            );
            let _ = writeln!(out, "        if ({break_cond}) {{");
            let _ = writeln!(out, "            {acc_var} = {break_val};");
            let _ = writeln!(out, "            break;");
            let _ = writeln!(out, "        }}");
            let _ = writeln!(out, "    }}");
            let _ = writeln!(out, "    {dst_expr} = {acc_var};");
            Ok(None)
        }
        "size_of" | "align_of" => {
            let is_size = method == "size_of";
            let type_arg = args
                .first()
                .ok_or_else(|| format!("{method}() missing type argument"))?;
            let type_name = match &type_arg.operand {
                Operand::Const(MirConst::Str(s)) => s.trim().to_string(),
                other => {
                    return Err(format!(
                        "{method}() expected constant type name, got {other:?}"
                    ));
                }
            };
            let expr = c_size_or_align_expr(ctx, &type_name, is_size)?;
            let _ = writeln!(out, "    {dst_expr} = {expr};");
            Ok(None)
        }
        _ => Err(format!("unknown global builtin `{method}`")),
    }
}

pub(crate) fn resolve_size_align_c_type(
    types: &CTypeRegistry,
    type_name: &str,
) -> Result<Option<String>, String> {
    match type_name {
        "()" | "Never" => Ok(None),
        "u8" | "i8" | "bool" | "u16" | "i16" | "u32" | "i32" | "f32" | "char" | "u64" | "i64"
        | "f64" | "usize" | "isize" => {
            let prim = prim_from_name(type_name).expect("matched prim");
            Ok(Some(c_ty_str(types, &Ty::Prim(prim))?))
        }
        "PanicInfo" => Ok(Some("FaroPanicInfo".to_string())),
        "String" | "Vec" | "Map" | "Shared" | "Store" | "Handle" | "Signal" | "View" | "Ref"
        | "MutRef" | "Ptr" | "MutPtr" | "Mmio" => Ok(Some("void *".to_string())),
        other => {
            let nty = Ty::Named {
                name: other.to_string(),
                args: Vec::new(),
            };
            if let Some(c_ty) = types.c_type_of(&nty) {
                return Ok(Some(c_ty));
            }
            Ok(Some("void *".to_string()))
        }
    }
}

fn c_size_or_align_expr(
    ctx: &FnEmitCtx<'_, '_>,
    type_name: &str,
    is_size: bool,
) -> Result<String, String> {
    let op = if is_size { "sizeof" } else { "_Alignof" };
    match type_name {
        "()" | "Never" => Ok(if is_size {
            "((size_t)0u)".to_string()
        } else {
            "((size_t)1u)".to_string()
        }),
        "str" | "Slice" | "MutSlice" | "StaticSlice" => Ok(if is_size {
            "((size_t)(2u * sizeof(void *)))".to_string()
        } else {
            "((size_t)_Alignof(void *))".to_string()
        }),
        other => {
            let c_ty = resolve_size_align_c_type(ctx.types, other)?
                .unwrap_or_else(|| "void *".to_string());
            Ok(format!("((size_t){op}({c_ty}))"))
        }
    }
}

fn lower_str_builtin(
    ctx: &mut FnEmitCtx<'_, '_>,
    target: &str,
    method: &str,
    args: &[MirArg],
    dst_expr: &str,
    call_span: &Span,
    out: &mut String,
) -> Result<Option<PreparedCall>, String> {
    if ctx.freestanding {
        if target == "String" {
            return Err(format!(
                "String.{method} requires Alloc and is not available in freestanding mode"
            ));
        }
        if matches!(
            method,
            "new"
                | "to_string"
                | "as_str"
                | "copy"
                | "concat"
                | "fmt"
                | "from_i64"
                | "from_u64"
                | "from_bytes"
        ) {
            return Err(format!(
                "{target}.{method} requires Alloc and is not available in freestanding mode"
            ));
        }
        if matches!(
            method,
            "contains" | "starts_with" | "ends_with" | "trim" | "parse_u64" | "parse_i64"
        ) {
            return Err(format!(
                "{target}.{method} is not available in freestanding mode"
            ));
        }
    }
    let file_lit = c_string_literal(&call_span.file);
    let offset = call_span.start as u32;
    let eval_arg = |ctx: &mut FnEmitCtx<'_, '_>, idx: usize, out: &mut String| {
        let arg = args
            .get(idx)
            .ok_or_else(|| format!("{target}.{method} missing argument {idx}"))?;
        ctx.lower_operand_expr_cur(&arg.operand, None, call_span, out, "    ")
    };

    match method {
        "new" => {
            let _ = writeln!(out, "    {dst_expr} = faro_str_static(\"\", 0u);");
        }
        "len" => {
            let s = eval_arg(ctx, 0, out)?;
            let _ = writeln!(out, "    {dst_expr} = faro_str_len({s});");
        }
        "is_empty" => {
            let s = eval_arg(ctx, 0, out)?;
            let _ = writeln!(out, "    {dst_expr} = faro_str_is_empty({s});");
        }
        "byte_at" => {
            let s = eval_arg(ctx, 0, out)?;
            let idx = eval_arg(ctx, 1, out)?;
            let _ = writeln!(
                out,
                "    {dst_expr} = faro_str_byte_at({s}, (size_t)({idx}), {file_lit}, {offset}u);"
            );
        }
        "slice" => {
            let s = eval_arg(ctx, 0, out)?;
            let start = eval_arg(ctx, 1, out)?;
            let end = eval_arg(ctx, 2, out)?;
            let _ = writeln!(
                out,
                "    {dst_expr} = faro_str_slice({s}, (size_t)({start}), (size_t)({end}), {file_lit}, {offset}u);"
            );
        }
        "bytes" | "as_bytes" => {
            let s = eval_arg(ctx, 0, out)?;
            let _ = writeln!(out, "    {dst_expr} = faro_str_as_bytes({s});");
        }
        "contains" => {
            let s = eval_arg(ctx, 0, out)?;
            let needle = eval_arg(ctx, 1, out)?;
            let _ = writeln!(out, "    {dst_expr} = faro_str_contains({s}, {needle});");
        }
        "starts_with" => {
            let s = eval_arg(ctx, 0, out)?;
            let prefix = eval_arg(ctx, 1, out)?;
            let _ = writeln!(out, "    {dst_expr} = faro_str_starts_with({s}, {prefix});");
        }
        "ends_with" => {
            let s = eval_arg(ctx, 0, out)?;
            let suffix = eval_arg(ctx, 1, out)?;
            let _ = writeln!(out, "    {dst_expr} = faro_str_ends_with({s}, {suffix});");
        }
        "trim" => {
            let s = eval_arg(ctx, 0, out)?;
            let _ = writeln!(out, "    {dst_expr} = faro_str_trim({s});");
        }
        "eq" => {
            let a = eval_arg(ctx, 0, out)?;
            let b = eval_arg(ctx, 1, out)?;
            let _ = writeln!(out, "    {dst_expr} = faro_str_eq({a}, {b});");
        }
        "parse_u64" => {
            let s = eval_arg(ctx, 0, out)?;
            let opt_ty = Ty::Named {
                name: "Option".into(),
                args: vec![Ty::Prim(PrimTy::U64)],
            };
            let opt_c = c_ty_str(ctx.types, &opt_ty)?;
            let tmp = ctx.next_tmp("opt");
            let _ = writeln!(out, "    {opt_c} {tmp} = {{0}};");
            let _ = writeln!(
                out,
                "    if (faro_str_parse_u64({s}, &{tmp}.value)) {{ {tmp}.is_some = true; }}"
            );
            let _ = writeln!(out, "    {dst_expr} = {tmp};");
        }
        "parse_i64" => {
            let s = eval_arg(ctx, 0, out)?;
            let opt_ty = Ty::Named {
                name: "Option".into(),
                args: vec![Ty::Prim(PrimTy::I64)],
            };
            let opt_c = c_ty_str(ctx.types, &opt_ty)?;
            let tmp = ctx.next_tmp("opt");
            let _ = writeln!(out, "    {opt_c} {tmp} = {{0}};");
            let _ = writeln!(
                out,
                "    if (faro_str_parse_i64({s}, &{tmp}.value)) {{ {tmp}.is_some = true; }}"
            );
            let _ = writeln!(out, "    {dst_expr} = {tmp};");
        }
        "to_string" | "as_str" | "copy" => {
            let s = eval_arg(ctx, 0, out)?;
            let _ = writeln!(out, "    {dst_expr} = faro_str_dup({s});");
        }
        "concat" => {
            if args.len() == 2 {
                let a = eval_arg(ctx, 0, out)?;
                let b = eval_arg(ctx, 1, out)?;
                let _ = writeln!(out, "    {dst_expr} = faro_str_concat({a}, {b});");
            } else {
                let parts = eval_arg(ctx, 0, out)?;
                let _ = writeln!(out, "    {dst_expr} = faro_str_concat_slice({parts});");
            }
        }
        "fmt" => {
            let tmpl = eval_arg(ctx, 0, out)?;
            let fmt_args = eval_arg(ctx, 1, out)?;
            let _ = writeln!(out, "    {dst_expr} = faro_str_fmt({tmpl}, {fmt_args});");
        }
        "from_i64" => {
            let v = eval_arg(ctx, 0, out)?;
            let _ = writeln!(out, "    {dst_expr} = faro_str_from_i64((int64_t)({v}));");
        }
        "from_u64" => {
            let v = eval_arg(ctx, 0, out)?;
            let _ = writeln!(out, "    {dst_expr} = faro_str_from_u64((uint64_t)({v}));");
        }
        "from_bytes" => {
            let sl = eval_arg(ctx, 0, out)?;
            let tmp = ctx.next_tmp("sl");
            let _ = writeln!(out, "    FaroSlice {tmp} = {sl};");
            let _ = writeln!(
                out,
                "    {dst_expr} = faro_str_from_bytes((const char *)({tmp}.ptr), {tmp}.len);"
            );
        }
        _ => return Err(format!("unknown {target} method `{method}`")),
    }
    Ok(None)
}

#[allow(clippy::too_many_arguments)]
fn lower_slice_builtin(
    ctx: &mut FnEmitCtx<'_, '_>,
    target: &str,
    method: &str,
    args: &[MirArg],
    dst_expr: &str,
    dst_ty: &Ty,
    call_span: &Span,
    out: &mut String,
) -> Result<Option<PreparedCall>, String> {
    let file_lit = c_string_literal(&call_span.file);
    let offset = call_span.start as u32;
    match method {
        "empty" => {
            let _ = writeln!(
                out,
                "    {dst_expr} = ((FaroSlice){{ .ptr = NULL, .len = 0u }});"
            );
            Ok(None)
        }
        "len" => {
            let s = ctx.lower_operand_expr_cur(
                &args.first().ok_or("Slice.len missing self")?.operand,
                None,
                call_span,
                out,
                "    ",
            )?;
            let _ = writeln!(out, "    {dst_expr} = ({s}).len;");
            Ok(None)
        }
        "is_empty" => {
            let s = ctx.lower_operand_expr_cur(
                &args.first().ok_or("Slice.is_empty missing self")?.operand,
                None,
                call_span,
                out,
                "    ",
            )?;
            let _ = writeln!(out, "    {dst_expr} = (({s}).len == 0u);");
            Ok(None)
        }
        "as_slice" => {
            let s = ctx.lower_operand_expr_cur(
                &args
                    .first()
                    .ok_or("MutSlice.as_slice missing self")?
                    .operand,
                None,
                call_span,
                out,
                "    ",
            )?;
            let _ = writeln!(out, "    {dst_expr} = {s};");
            Ok(None)
        }
        "at" => {
            let self_arg = args.first().ok_or("Slice.at missing self")?;
            let idx_arg = args.get(1).ok_or("Slice.at missing index")?;
            let self_ty = ctx.resolve_operand_ty_cur(&self_arg.operand)?;
            let elem_ty = named_type_arg(&self_ty, 0)
                .ok_or_else(|| format!("{target}.at receiver missing element type"))?;
            let elem_c = c_ty_str(ctx.types, &elem_ty)?;
            let sl_expr =
                ctx.lower_operand_expr_cur(&self_arg.operand, None, call_span, out, "    ")?;
            let idx_expr =
                ctx.lower_operand_expr_cur(&idx_arg.operand, None, call_span, out, "    ")?;
            let sl_var = ctx.next_tmp("sl");
            let idx_var = ctx.next_tmp("idx");
            let _ = writeln!(out, "    FaroSlice {sl_var} = {sl_expr};");
            let _ = writeln!(out, "    size_t {idx_var} = (size_t)({idx_expr});");
            let _ = writeln!(
                out,
                "    faro_slice_bounds_check({idx_var}, {sl_var}.len, {file_lit}, {offset}u);"
            );
            let _ = writeln!(
                out,
                "    {dst_expr} = &(((const {elem_c} *)({sl_var}.ptr))[{idx_var}]);"
            );
            Ok(None)
        }
        "at_mut" => {
            let self_arg = args.first().ok_or("MutSlice.at_mut missing self")?;
            let idx_arg = args.get(1).ok_or("MutSlice.at_mut missing index")?;
            let (sl_ptr, self_ty) = lower_inout_ptr_arg(ctx, self_arg, call_span, out)?;
            let elem_ty = named_type_arg(&self_ty, 0)
                .ok_or_else(|| "MutSlice.at_mut receiver missing element type".to_string())?;
            let elem_c = c_ty_str(ctx.types, &elem_ty)?;
            let idx_expr =
                ctx.lower_operand_expr_cur(&idx_arg.operand, None, call_span, out, "    ")?;
            let idx_var = ctx.next_tmp("idx");
            let sl_var = ctx.next_tmp("msl");
            let _ = writeln!(out, "    FaroSlice *{sl_var} = {sl_ptr};");
            let _ = writeln!(out, "    size_t {idx_var} = (size_t)({idx_expr});");
            let _ = writeln!(
                out,
                "    faro_slice_bounds_check({idx_var}, {sl_var}->len, {file_lit}, {offset}u);"
            );
            let _ = writeln!(
                out,
                "    {dst_expr} = &((({elem_c} *)(uintptr_t)({sl_var}->ptr))[{idx_var}]);"
            );
            Ok(None)
        }
        "get" => {
            let self_arg = args.first().ok_or("Slice.get missing self")?;
            let idx_arg = args.get(1).ok_or("Slice.get missing index")?;
            let self_ty = ctx.resolve_operand_ty_cur(&self_arg.operand)?;
            let elem_ty = named_type_arg(&self_ty, 0)
                .ok_or_else(|| format!("{target}.get receiver missing element type"))?;
            let elem_c = c_ty_str(ctx.types, &elem_ty)?;
            let opt_c = c_ty_str(ctx.types, dst_ty)?;
            let returns_ref = named_type_arg(dst_ty, 0).is_some_and(|t| is_ref_type(&t));

            let sl_expr =
                ctx.lower_operand_expr_cur(&self_arg.operand, None, call_span, out, "    ")?;
            let idx_expr =
                ctx.lower_operand_expr_cur(&idx_arg.operand, None, call_span, out, "    ")?;
            let sl_var = ctx.next_tmp("sl");
            let idx_var = ctx.next_tmp("idx");
            let opt_var = ctx.next_tmp("opt");
            let _ = writeln!(out, "    FaroSlice {sl_var} = {sl_expr};");
            let _ = writeln!(out, "    size_t {idx_var} = (size_t)({idx_expr});");
            let _ = writeln!(out, "    {opt_c} {opt_var} = {{0}};");
            let _ = writeln!(out, "    if ({idx_var} < {sl_var}.len) {{");
            let _ = writeln!(out, "        {opt_var}.is_some = true;");
            if returns_ref {
                let _ = writeln!(
                    out,
                    "        {opt_var}.value = &(((const {elem_c} *)({sl_var}.ptr))[{idx_var}]);"
                );
            } else if let Some(dup_fn) = ctx.types.dup_fn_name(&elem_ty) {
                let _ = writeln!(
                    out,
                    "        {opt_var}.value = {dup_fn}(((const {elem_c} *)({sl_var}.ptr))[{idx_var}]);"
                );
            } else {
                let _ = writeln!(
                    out,
                    "        {opt_var}.value = ((const {elem_c} *)({sl_var}.ptr))[{idx_var}];"
                );
            }
            let _ = writeln!(out, "    }}");
            let _ = writeln!(out, "    {dst_expr} = {opt_var};");
            Ok(None)
        }
        "slice" => {
            let self_arg = args.first().ok_or("Slice.slice missing self")?;
            let start_arg = args.get(1).ok_or("Slice.slice missing start")?;
            let end_arg = args.get(2).ok_or("Slice.slice missing end")?;
            let self_ty = ctx.resolve_operand_ty_cur(&self_arg.operand)?;
            let elem_ty = named_type_arg(&self_ty, 0)
                .ok_or_else(|| format!("{target}.slice receiver missing element type"))?;
            let elem_c = c_ty_str(ctx.types, &elem_ty)?;
            let sl_expr =
                ctx.lower_operand_expr_cur(&self_arg.operand, None, call_span, out, "    ")?;
            let start_expr =
                ctx.lower_operand_expr_cur(&start_arg.operand, None, call_span, out, "    ")?;
            let end_expr =
                ctx.lower_operand_expr_cur(&end_arg.operand, None, call_span, out, "    ")?;
            let sl_var = ctx.next_tmp("sl");
            let start_var = ctx.next_tmp("s");
            let end_var = ctx.next_tmp("e");
            let _ = writeln!(out, "    FaroSlice {sl_var} = {sl_expr};");
            let _ = writeln!(out, "    size_t {start_var} = (size_t)({start_expr});");
            let _ = writeln!(out, "    size_t {end_var} = (size_t)({end_expr});");
            let _ = writeln!(
                out,
                "    if ({start_var} > {end_var} || {end_var} > {sl_var}.len) {{\n\
                 \x20       faro_trap(\"bounds\", \"slice out of bounds\", {file_lit}, {offset}u);\n\
                 \x20   }}"
            );
            let _ = writeln!(
                out,
                "    {dst_expr} = ((FaroSlice){{ .ptr = ({end_var} == {start_var}) ? NULL : (const void *)(&(((const {elem_c} *)({sl_var}.ptr))[{start_var}])), .len = {end_var} - {start_var} }});"
            );
            Ok(None)
        }
        "split_at" => {
            let self_arg = args.first().ok_or("Slice.split_at missing self")?;
            let mid_arg = args.get(1).ok_or("Slice.split_at missing mid")?;
            let self_ty = ctx.resolve_operand_ty_cur(&self_arg.operand)?;
            let elem_ty = named_type_arg(&self_ty, 0)
                .ok_or_else(|| format!("{target}.split_at receiver missing element type"))?;
            let elem_c = c_ty_str(ctx.types, &elem_ty)?;
            let dst_c = c_ty_str(ctx.types, dst_ty)?;
            let sl_expr =
                ctx.lower_operand_expr_cur(&self_arg.operand, None, call_span, out, "    ")?;
            let mid_expr =
                ctx.lower_operand_expr_cur(&mid_arg.operand, None, call_span, out, "    ")?;
            let sl_var = ctx.next_tmp("sl");
            let mid_var = ctx.next_tmp("mid");
            let pair_var = ctx.next_tmp("split");
            let _ = writeln!(out, "    FaroSlice {sl_var} = {sl_expr};");
            let _ = writeln!(out, "    size_t {mid_var} = (size_t)({mid_expr});");
            let _ = writeln!(
                out,
                "    if ({mid_var} > {sl_var}.len) {{\n\
                 \x20       faro_trap(\"bounds\", \"slice split_at out of bounds\", {file_lit}, {offset}u);\n\
                 \x20   }}"
            );
            let _ = writeln!(out, "    {dst_c} {pair_var} = {{0}};");
            let _ = writeln!(
                out,
                "    {pair_var}.f0 = ((FaroSlice){{ .ptr = ({mid_var} == 0u) ? NULL : {sl_var}.ptr, .len = {mid_var} }});"
            );
            let _ = writeln!(
                out,
                "    {pair_var}.f1 = ((FaroSlice){{ .ptr = ({mid_var} == {sl_var}.len) ? NULL : (const void *)(&(((const {elem_c} *)({sl_var}.ptr))[{mid_var}])), .len = {sl_var}.len - {mid_var} }});"
            );
            let _ = writeln!(out, "    {dst_expr} = {pair_var};");
            Ok(None)
        }
        "swap" => {
            let self_arg = args.first().ok_or("MutSlice.swap missing self")?;
            let i_arg = args.get(1).ok_or("MutSlice.swap missing i")?;
            let j_arg = args.get(2).ok_or("MutSlice.swap missing j")?;
            let (sl_ptr, self_ty) = lower_inout_ptr_arg(ctx, self_arg, call_span, out)?;
            let elem_ty = named_type_arg(&self_ty, 0)
                .ok_or_else(|| "MutSlice.swap receiver missing element type".to_string())?;
            let elem_c = c_ty_str(ctx.types, &elem_ty)?;
            let i_expr =
                ctx.lower_operand_expr_cur(&i_arg.operand, None, call_span, out, "    ")?;
            let j_expr =
                ctx.lower_operand_expr_cur(&j_arg.operand, None, call_span, out, "    ")?;
            let sl_var = ctx.next_tmp("msl");
            let i_var = ctx.next_tmp("si");
            let j_var = ctx.next_tmp("sj");
            let tmp_var = ctx.next_tmp("swp");
            let _ = writeln!(out, "    FaroSlice *{sl_var} = {sl_ptr};");
            let _ = writeln!(out, "    size_t {i_var} = (size_t)({i_expr});");
            let _ = writeln!(out, "    size_t {j_var} = (size_t)({j_expr});");
            let _ = writeln!(
                out,
                "    faro_slice_bounds_check({i_var}, {sl_var}->len, {file_lit}, {offset}u);\n\
                 \x20   faro_slice_bounds_check({j_var}, {sl_var}->len, {file_lit}, {offset}u);\n\
                 \x20   if ({i_var} != {j_var}) {{\n\
                 \x20       {elem_c} *{swp_p} = ({elem_c} *)(uintptr_t)({sl_var}->ptr);\n\
                 \x20       {elem_c} {tmp_var} = {swp_p}[{i_var}];\n\
                 \x20       {swp_p}[{i_var}] = {swp_p}[{j_var}];\n\
                 \x20       {swp_p}[{j_var}] = {tmp_var};\n\
                 \x20   }}\n\
                 \x20   {dst_expr} = ((FaroUnit){{0}});",
                swp_p = ctx.next_tmp("sptr")
            );
            Ok(None)
        }
        "set" => {
            let self_arg = args.first().ok_or("MutSlice.set missing self")?;
            let idx_arg = args.get(1).ok_or("MutSlice.set missing index")?;
            let val_arg = args.get(2).ok_or("MutSlice.set missing value")?;
            let (sl_ptr, self_ty) = lower_inout_ptr_arg(ctx, self_arg, call_span, out)?;
            let elem_ty = named_type_arg(&self_ty, 0)
                .ok_or_else(|| "MutSlice.set receiver missing element type".to_string())?;
            let elem_c = c_ty_str(ctx.types, &elem_ty)?;
            let idx_expr =
                ctx.lower_operand_expr_cur(&idx_arg.operand, None, call_span, out, "    ")?;
            let val_expr = ctx.lower_operand_expr_cur(
                &val_arg.operand,
                Some(&elem_ty),
                call_span,
                out,
                "    ",
            )?;
            let sl_var = ctx.next_tmp("msl");
            let idx_var = ctx.next_tmp("idx");
            let val_var = ctx.next_tmp("val");
            let ptr_var = ctx.next_tmp("mptr");
            let _ = writeln!(out, "    FaroSlice *{sl_var} = {sl_ptr};");
            let _ = writeln!(out, "    size_t {idx_var} = (size_t)({idx_expr});");
            let _ = writeln!(out, "    {elem_c} {val_var} = {val_expr};");
            let _ = writeln!(
                out,
                "    faro_slice_bounds_check({idx_var}, {sl_var}->len, {file_lit}, {offset}u);"
            );
            let _ = writeln!(
                out,
                "    {elem_c} *{ptr_var} = ({elem_c} *)(uintptr_t)({sl_var}->ptr);"
            );
            if let Some(drop_fn) = ctx.types.drop_fn_name(&elem_ty) {
                let _ = writeln!(out, "    {drop_fn}({ptr_var}[{idx_var}]);");
            }
            let _ = writeln!(out, "    {ptr_var}[{idx_var}] = {val_var};");
            let _ = writeln!(out, "    {dst_expr} = ((FaroUnit){{0}});");
            Ok(None)
        }
        _ => Err(format!("unknown {target} method `{method}`")),
    }
}

fn vec_elem_ty_from_receiver(ty: &Ty) -> Result<Ty, String> {
    match normalize_ty(ty) {
        Ty::Named { name, args } if name == "Vec" => args
            .first()
            .cloned()
            .ok_or_else(|| "Vec<T> missing element type".to_string()),
        Ty::Named { name, .. } if name == "Bytes" => Ok(Ty::Prim(PrimTy::U8)),
        other => Err(format!("expected Vec<T>, got `{}`", other.display())),
    }
}

fn lower_vec_builtin(
    ctx: &mut FnEmitCtx<'_, '_>,
    method: &str,
    args: &[MirArg],
    dst_expr: &str,
    dst_ty: &Ty,
    call_span: &Span,
    out: &mut String,
) -> Result<Option<PreparedCall>, String> {
    let file_lit = c_string_literal(&call_span.file);
    let offset = call_span.start as u32;
    match method {
        "new" => {
            let elem_ty = vec_elem_ty_from_receiver(dst_ty)?;
            let ops = ensure_elem_ops(ctx.program, ctx.helpers, &elem_ty)?;
            let _ = writeln!(out, "    {dst_expr} = faro_vec_new({ops});");
            Ok(None)
        }
        "with_capacity" => {
            let elem_ty = vec_elem_ty_from_receiver(dst_ty)?;
            let ops = ensure_elem_ops(ctx.program, ctx.helpers, &elem_ty)?;
            let cap_arg = args.first().ok_or("Vec.with_capacity missing capacity")?;
            let cap_expr =
                ctx.lower_operand_expr_cur(&cap_arg.operand, None, call_span, out, "    ")?;
            let _ = writeln!(
                out,
                "    {dst_expr} = faro_vec_with_capacity({ops}, (size_t)({cap_expr}));"
            );
            Ok(None)
        }
        "len" => {
            let v = ctx.lower_operand_expr_cur(
                &args.first().ok_or("Vec.len missing self")?.operand,
                None,
                call_span,
                out,
                "    ",
            )?;
            let _ = writeln!(out, "    {dst_expr} = faro_vec_len({v});");
            Ok(None)
        }
        "is_empty" => {
            let v = ctx.lower_operand_expr_cur(
                &args.first().ok_or("Vec.is_empty missing self")?.operand,
                None,
                call_span,
                out,
                "    ",
            )?;
            let _ = writeln!(out, "    {dst_expr} = faro_vec_is_empty({v});");
            Ok(None)
        }
        "push" | "try_push" => {
            let self_arg = args.first().ok_or("Vec.push missing self")?;
            let val_arg = args.get(1).ok_or("Vec.push missing value")?;
            let (vec_ptr, vec_ty) = lower_inout_ptr_arg(ctx, self_arg, call_span, out)?;
            let elem_ty = vec_elem_ty_from_receiver(&vec_ty)?;
            let elem_c = c_ty_str(ctx.types, &elem_ty)?;
            let val_expr = ctx.lower_operand_expr_cur(
                &val_arg.operand,
                Some(&elem_ty),
                call_span,
                out,
                "    ",
            )?;
            let elem_var = ctx.next_tmp("velem");
            let _ = writeln!(out, "    {elem_c} {elem_var} = {val_expr};");
            let _ = writeln!(out, "    faro_vec_push({vec_ptr}, &{elem_var});");
            if method == "try_push" {
                let err_ty = Ty::Named {
                    name: "AllocErr".into(),
                    args: Vec::new(),
                };
                let res_ty = Ty::Named {
                    name: "Result".into(),
                    args: vec![Ty::Prim(PrimTy::Unit), err_ty.clone()],
                };
                let res_c = c_ty_str(ctx.types, &res_ty)?;
                Ok(Some(PreparedCall {
                    call_expr: format!(
                        "(({res_c}){{ .is_ok = true, .u = {{ .ok = ((FaroUnit){{0}}) }} }})"
                    ),
                    ret_ty: res_ty,
                    is_fallible: true,
                    err_ty,
                }))
            } else {
                let _ = writeln!(out, "    {dst_expr} = ((FaroUnit){{0}});");
                Ok(None)
            }
        }
        "pop" => {
            let self_arg = args.first().ok_or("Vec.pop missing self")?;
            let (vec_ptr, vec_ty) = lower_inout_ptr_arg(ctx, self_arg, call_span, out)?;
            let elem_ty = vec_elem_ty_from_receiver(&vec_ty)?;
            let opt_ty = Ty::Named {
                name: "Option".into(),
                args: vec![elem_ty],
            };
            let opt_c = c_ty_str(ctx.types, &opt_ty)?;
            let opt_var = ctx.next_tmp("opt");
            let _ = writeln!(out, "    {opt_c} {opt_var} = {{0}};");
            let _ = writeln!(
                out,
                "    if (faro_vec_pop({vec_ptr}, &{opt_var}.value)) {{ {opt_var}.is_some = true; }}"
            );
            let _ = writeln!(out, "    {dst_expr} = {opt_var};");
            Ok(None)
        }
        "at" => {
            let self_arg = args.first().ok_or("Vec.at missing self")?;
            let idx_arg = args.get(1).ok_or("Vec.at missing index")?;
            let self_ty = ctx.resolve_operand_ty_cur(&self_arg.operand)?;
            let elem_ty = vec_elem_ty_from_receiver(&self_ty)?;
            let elem_c = c_ty_str(ctx.types, &elem_ty)?;
            let v_expr =
                ctx.lower_operand_expr_cur(&self_arg.operand, None, call_span, out, "    ")?;
            let idx_expr =
                ctx.lower_operand_expr_cur(&idx_arg.operand, None, call_span, out, "    ")?;
            let _ = writeln!(
                out,
                "    {dst_expr} = (const {elem_c} *)faro_vec_get({v_expr}, (size_t)({idx_expr}), {file_lit}, {offset}u);"
            );
            Ok(None)
        }
        "at_mut" => {
            let self_arg = args.first().ok_or("Vec.at_mut missing self")?;
            let idx_arg = args.get(1).ok_or("Vec.at_mut missing index")?;
            let (vec_ptr, vec_ty) = lower_inout_ptr_arg(ctx, self_arg, call_span, out)?;
            let elem_ty = vec_elem_ty_from_receiver(&vec_ty)?;
            let elem_c = c_ty_str(ctx.types, &elem_ty)?;
            let idx_expr =
                ctx.lower_operand_expr_cur(&idx_arg.operand, None, call_span, out, "    ")?;
            let _ = writeln!(
                out,
                "    {dst_expr} = ({elem_c} *)faro_vec_get_mut({vec_ptr}, (size_t)({idx_expr}), {file_lit}, {offset}u);"
            );
            Ok(None)
        }
        "take_at" => {
            let self_arg = args.first().ok_or("Vec.take_at missing self")?;
            let idx_arg = args.get(1).ok_or("Vec.take_at missing index")?;
            let (vec_ptr, vec_ty) = lower_inout_ptr_arg(ctx, self_arg, call_span, out)?;
            let elem_ty = vec_elem_ty_from_receiver(&vec_ty)?;
            let elem_c = c_ty_str(ctx.types, &elem_ty)?;
            let idx_expr =
                ctx.lower_operand_expr_cur(&idx_arg.operand, None, call_span, out, "    ")?;
            let tmp = ctx.next_tmp("taken");
            let _ = writeln!(out, "    {elem_c} {tmp} = {{0}};");
            let _ = writeln!(
                out,
                "    faro_vec_take_at({vec_ptr}, (size_t)({idx_expr}), &{tmp}, {file_lit}, {offset}u);"
            );
            let _ = writeln!(out, "    {dst_expr} = {tmp};");
            Ok(None)
        }
        "swap" => {
            let self_arg = args.first().ok_or("Vec.swap missing self")?;
            let i_arg = args.get(1).ok_or("Vec.swap missing i")?;
            let j_arg = args.get(2).ok_or("Vec.swap missing j")?;
            let (vec_ptr, _) = lower_inout_ptr_arg(ctx, self_arg, call_span, out)?;
            let i_expr =
                ctx.lower_operand_expr_cur(&i_arg.operand, None, call_span, out, "    ")?;
            let j_expr =
                ctx.lower_operand_expr_cur(&j_arg.operand, None, call_span, out, "    ")?;
            let _ = writeln!(
                out,
                "    faro_vec_swap({vec_ptr}, (size_t)({i_expr}), (size_t)({j_expr}), {file_lit}, {offset}u);"
            );
            let _ = writeln!(out, "    {dst_expr} = ((FaroUnit){{0}});");
            Ok(None)
        }
        "get" => {
            let self_arg = args.first().ok_or("Vec.get missing self")?;
            let idx_arg = args.get(1).ok_or("Vec.get missing index")?;
            let self_ty = ctx.resolve_operand_ty_cur(&self_arg.operand)?;
            let elem_ty = vec_elem_ty_from_receiver(&self_ty)?;
            let elem_c = c_ty_str(ctx.types, &elem_ty)?;
            let opt_c = c_ty_str(ctx.types, dst_ty)?;
            let returns_ref = named_type_arg(dst_ty, 0).is_some_and(|t| is_ref_type(&t));

            let v_expr =
                ctx.lower_operand_expr_cur(&self_arg.operand, None, call_span, out, "    ")?;
            let idx_expr =
                ctx.lower_operand_expr_cur(&idx_arg.operand, None, call_span, out, "    ")?;
            let v_var = ctx.next_tmp("vec");
            let idx_var = ctx.next_tmp("idx");
            let opt_var = ctx.next_tmp("opt");
            let _ = writeln!(out, "    FaroVec {v_var} = {v_expr};");
            let _ = writeln!(out, "    size_t {idx_var} = (size_t)({idx_expr});");
            let _ = writeln!(out, "    {opt_c} {opt_var} = {{0}};");
            let _ = writeln!(out, "    if ({idx_var} < faro_vec_len({v_var})) {{");
            let _ = writeln!(out, "        {opt_var}.is_some = true;");
            if returns_ref {
                let _ = writeln!(
                    out,
                    "        {opt_var}.value = (const {elem_c} *)faro_vec_get({v_var}, {idx_var}, {file_lit}, {offset}u);"
                );
            } else {
                let elem_expr = format!(
                    "(*(const {elem_c} *)faro_vec_get({v_var}, {idx_var}, {file_lit}, {offset}u))"
                );
                if let Some(dup_fn) = ctx.types.dup_fn_name(&elem_ty) {
                    let _ = writeln!(out, "        {opt_var}.value = {dup_fn}({elem_expr});");
                } else {
                    let _ = writeln!(out, "        {opt_var}.value = {elem_expr};");
                }
            }
            let _ = writeln!(out, "    }}");
            let _ = writeln!(out, "    {dst_expr} = {opt_var};");
            Ok(None)
        }
        "set" => {
            let self_arg = args.first().ok_or("Vec.set missing self")?;
            let idx_arg = args.get(1).ok_or("Vec.set missing index")?;
            let val_arg = args.get(2).ok_or("Vec.set missing value")?;
            let (vec_ptr, vec_ty) = lower_inout_ptr_arg(ctx, self_arg, call_span, out)?;
            let elem_ty = vec_elem_ty_from_receiver(&vec_ty)?;
            let elem_c = c_ty_str(ctx.types, &elem_ty)?;
            let idx_expr =
                ctx.lower_operand_expr_cur(&idx_arg.operand, None, call_span, out, "    ")?;
            let val_expr = ctx.lower_operand_expr_cur(
                &val_arg.operand,
                Some(&elem_ty),
                call_span,
                out,
                "    ",
            )?;
            let elem_var = ctx.next_tmp("velem");
            let _ = writeln!(out, "    {elem_c} {elem_var} = {val_expr};");
            let _ = writeln!(
                out,
                "    faro_vec_set({vec_ptr}, (size_t)({idx_expr}), &{elem_var}, {file_lit}, {offset}u);"
            );
            let _ = writeln!(out, "    {dst_expr} = ((FaroUnit){{0}});");
            Ok(None)
        }
        "clear" => {
            let self_arg = args.first().ok_or("Vec.clear missing self")?;
            let (vec_ptr, _) = lower_inout_ptr_arg(ctx, self_arg, call_span, out)?;
            let _ = writeln!(out, "    faro_vec_clear({vec_ptr});");
            let _ = writeln!(out, "    {dst_expr} = ((FaroUnit){{0}});");
            Ok(None)
        }
        "as_slice" => {
            let v = ctx.lower_operand_expr_cur(
                &args.first().ok_or("Vec.as_slice missing self")?.operand,
                None,
                call_span,
                out,
                "    ",
            )?;
            let _ = writeln!(out, "    {dst_expr} = faro_vec_as_slice({v});");
            Ok(None)
        }
        "as_mut_slice" => {
            let self_arg = args.first().ok_or("Vec.as_mut_slice missing self")?;
            let (vec_ptr, _) = lower_inout_ptr_arg(ctx, self_arg, call_span, out)?;
            let _ = writeln!(out, "    {dst_expr} = faro_vec_as_mut_slice({vec_ptr});");
            Ok(None)
        }
        "copy" => {
            let v = ctx.lower_operand_expr_cur(
                &args.first().ok_or("Vec.copy missing self")?.operand,
                None,
                call_span,
                out,
                "    ",
            )?;
            let _ = writeln!(out, "    {dst_expr} = faro_vec_copy({v});");
            Ok(None)
        }
        _ => Err(format!("unknown Vec method `{method}`")),
    }
}

fn lower_string_builder_builtin(
    ctx: &mut FnEmitCtx<'_, '_>,
    method: &str,
    args: &[MirArg],
    dst_expr: &str,
    call_span: &Span,
    out: &mut String,
) -> Result<Option<PreparedCall>, String> {
    match method {
        "new" => {
            let _ = writeln!(out, "    {dst_expr} = faro_sb_new();");
            Ok(None)
        }
        "push_str" => {
            let self_arg = args.first().ok_or("StringBuilder.push_str missing self")?;
            let s_arg = args.get(1).ok_or("StringBuilder.push_str missing s")?;
            let (sb_ptr, _) = lower_inout_ptr_arg(ctx, self_arg, call_span, out)?;
            let s_expr =
                ctx.lower_operand_expr_cur(&s_arg.operand, None, call_span, out, "    ")?;
            let _ = writeln!(out, "    faro_sb_push_str({sb_ptr}, {s_expr});");
            let _ = writeln!(out, "    {dst_expr} = ((FaroUnit){{0}});");
            Ok(None)
        }
        "push_byte" => {
            let self_arg = args.first().ok_or("StringBuilder.push_byte missing self")?;
            let b_arg = args.get(1).ok_or("StringBuilder.push_byte missing b")?;
            let (sb_ptr, _) = lower_inout_ptr_arg(ctx, self_arg, call_span, out)?;
            let b_expr =
                ctx.lower_operand_expr_cur(&b_arg.operand, None, call_span, out, "    ")?;
            let _ = writeln!(out, "    faro_sb_push_byte({sb_ptr}, (uint8_t)({b_expr}));");
            let _ = writeln!(out, "    {dst_expr} = ((FaroUnit){{0}});");
            Ok(None)
        }
        "len" => {
            let sb = ctx.lower_operand_expr_cur(
                &args
                    .first()
                    .ok_or("StringBuilder.len missing self")?
                    .operand,
                None,
                call_span,
                out,
                "    ",
            )?;
            let _ = writeln!(out, "    {dst_expr} = faro_sb_len({sb});");
            Ok(None)
        }
        "is_empty" => {
            let sb = ctx.lower_operand_expr_cur(
                &args
                    .first()
                    .ok_or("StringBuilder.is_empty missing self")?
                    .operand,
                None,
                call_span,
                out,
                "    ",
            )?;
            let _ = writeln!(out, "    {dst_expr} = faro_sb_is_empty({sb});");
            Ok(None)
        }
        "finish" => {
            let sb = ctx.lower_operand_expr_cur(
                &args
                    .first()
                    .ok_or("StringBuilder.finish missing self")?
                    .operand,
                None,
                call_span,
                out,
                "    ",
            )?;
            let _ = writeln!(out, "    {dst_expr} = faro_sb_finish({sb});");
            Ok(None)
        }
        _ => Err(format!("unknown StringBuilder method `{method}`")),
    }
}

fn map_kv_tys(ty: &Ty) -> Result<(Ty, Ty), String> {
    match normalize_ty(ty) {
        Ty::Named { name, args } if name == "Map" && args.len() >= 2 => {
            Ok((args[0].clone(), args[1].clone()))
        }
        other => Err(format!("expected Map<K, V>, got `{}`", other.display())),
    }
}

fn lower_map_builtin(
    ctx: &mut FnEmitCtx<'_, '_>,
    method: &str,
    args: &[MirArg],
    dst_expr: &str,
    dst_ty: &Ty,
    call_span: &Span,
    out: &mut String,
) -> Result<Option<PreparedCall>, String> {
    match method {
        "new" => {
            let (k_ty, v_ty) = map_kv_tys(dst_ty)?;
            let k_ops = ensure_elem_ops(ctx.program, ctx.helpers, &k_ty)?;
            let v_ops = ensure_elem_ops(ctx.program, ctx.helpers, &v_ty)?;
            let _ = writeln!(out, "    {dst_expr} = faro_map_new({k_ops}, {v_ops});");
            Ok(None)
        }
        "len" => {
            let m = ctx.lower_operand_expr_cur(
                &args.first().ok_or("Map.len missing self")?.operand,
                None,
                call_span,
                out,
                "    ",
            )?;
            let _ = writeln!(out, "    {dst_expr} = faro_map_len({m});");
            Ok(None)
        }
        "is_empty" => {
            let m = ctx.lower_operand_expr_cur(
                &args.first().ok_or("Map.is_empty missing self")?.operand,
                None,
                call_span,
                out,
                "    ",
            )?;
            let _ = writeln!(out, "    {dst_expr} = (faro_map_len({m}) == 0u);");
            Ok(None)
        }
        "contains" => {
            let self_arg = args.first().ok_or("Map.contains missing self")?;
            let key_arg = args.get(1).ok_or("Map.contains missing key")?;
            let self_ty = ctx.resolve_operand_ty_cur(&self_arg.operand)?;
            let (k_ty, _) = map_kv_tys(&self_ty)?;
            let k_c = c_ty_str(ctx.types, &k_ty)?;
            let m_expr =
                ctx.lower_operand_expr_cur(&self_arg.operand, None, call_span, out, "    ")?;
            let k_expr =
                ctx.lower_operand_expr_cur(&key_arg.operand, Some(&k_ty), call_span, out, "    ")?;
            let k_var = ctx.next_tmp("mkey");
            let _ = writeln!(out, "    {k_c} {k_var} = {k_expr};");
            let _ = writeln!(
                out,
                "    {dst_expr} = faro_map_contains({m_expr}, &{k_var});"
            );
            Ok(None)
        }
        "get" => {
            let self_arg = args.first().ok_or("Map.get missing self")?;
            let key_arg = args.get(1).ok_or("Map.get missing key")?;
            let self_ty = ctx.resolve_operand_ty_cur(&self_arg.operand)?;
            let (k_ty, v_ty) = map_kv_tys(&self_ty)?;
            let k_c = c_ty_str(ctx.types, &k_ty)?;
            let v_c = c_ty_str(ctx.types, &v_ty)?;
            let opt_c = c_ty_str(ctx.types, dst_ty)?;
            let returns_ref = named_type_arg(dst_ty, 0).is_some_and(|t| is_ref_type(&t));

            let m_expr =
                ctx.lower_operand_expr_cur(&self_arg.operand, None, call_span, out, "    ")?;
            let k_expr =
                ctx.lower_operand_expr_cur(&key_arg.operand, Some(&k_ty), call_span, out, "    ")?;
            let k_var = ctx.next_tmp("mkey");
            let found_var = ctx.next_tmp("mfound");
            let opt_var = ctx.next_tmp("opt");
            let _ = writeln!(out, "    {k_c} {k_var} = {k_expr};");
            let _ = writeln!(
                out,
                "    const {v_c} *{found_var} = (const {v_c} *)faro_map_get({m_expr}, &{k_var});"
            );
            let _ = writeln!(out, "    {opt_c} {opt_var} = {{0}};");
            let _ = writeln!(out, "    if ({found_var} != NULL) {{");
            let _ = writeln!(out, "        {opt_var}.is_some = true;");
            if returns_ref {
                let _ = writeln!(out, "        {opt_var}.value = {found_var};");
            } else if let Some(dup_fn) = ctx.types.dup_fn_name(&v_ty) {
                let _ = writeln!(out, "        {opt_var}.value = {dup_fn}(*{found_var});");
            } else {
                let _ = writeln!(out, "        {opt_var}.value = *{found_var};");
            }
            let _ = writeln!(out, "    }}");
            let _ = writeln!(out, "    {dst_expr} = {opt_var};");
            Ok(None)
        }
        "insert" => {
            let self_arg = args.first().ok_or("Map.insert missing self")?;
            let key_arg = args.get(1).ok_or("Map.insert missing key")?;
            let val_arg = args.get(2).ok_or("Map.insert missing value")?;
            let (map_ptr, map_ty) = lower_inout_ptr_arg(ctx, self_arg, call_span, out)?;
            let (k_ty, v_ty) = map_kv_tys(&map_ty)?;
            let k_c = c_ty_str(ctx.types, &k_ty)?;
            let v_c = c_ty_str(ctx.types, &v_ty)?;
            let k_expr =
                ctx.lower_operand_expr_cur(&key_arg.operand, Some(&k_ty), call_span, out, "    ")?;
            let v_expr =
                ctx.lower_operand_expr_cur(&val_arg.operand, Some(&v_ty), call_span, out, "    ")?;
            let k_var = ctx.next_tmp("mkey");
            let v_var = ctx.next_tmp("mval");
            let _ = writeln!(out, "    {k_c} {k_var} = {k_expr};");
            let _ = writeln!(out, "    {v_c} {v_var} = {v_expr};");

            if matches!(normalize_ty(dst_ty), Ty::Prim(PrimTy::Bool)) {
                let _ = writeln!(
                    out,
                    "    {dst_expr} = faro_map_insert({map_ptr}, &{k_var}, &{v_var});"
                );
            } else {
                let opt_ty = Ty::Named {
                    name: "Option".into(),
                    args: vec![v_ty],
                };
                let opt_c = c_ty_str(ctx.types, &opt_ty)?;
                let opt_var = ctx.next_tmp("opt");
                let _ = writeln!(out, "    {opt_c} {opt_var} = {{0}};");
                let _ = writeln!(
                    out,
                    "    if (!faro_map_insert_old({map_ptr}, &{k_var}, &{v_var}, &{opt_var}.value)) {{ {opt_var}.is_some = true; }}"
                );
                let _ = writeln!(out, "    {dst_expr} = {opt_var};");
            }
            Ok(None)
        }
        "remove" => {
            let self_arg = args.first().ok_or("Map.remove missing self")?;
            let key_arg = args.get(1).ok_or("Map.remove missing key")?;
            let (map_ptr, map_ty) = lower_inout_ptr_arg(ctx, self_arg, call_span, out)?;
            let (k_ty, v_ty) = map_kv_tys(&map_ty)?;
            let k_c = c_ty_str(ctx.types, &k_ty)?;
            let k_expr =
                ctx.lower_operand_expr_cur(&key_arg.operand, Some(&k_ty), call_span, out, "    ")?;
            let k_var = ctx.next_tmp("mkey");
            let opt_ty = Ty::Named {
                name: "Option".into(),
                args: vec![v_ty],
            };
            let opt_c = c_ty_str(ctx.types, &opt_ty)?;
            let opt_var = ctx.next_tmp("opt");
            let _ = writeln!(out, "    {k_c} {k_var} = {k_expr};");
            let _ = writeln!(out, "    {opt_c} {opt_var} = {{0}};");
            let _ = writeln!(
                out,
                "    if (faro_map_remove({map_ptr}, &{k_var}, &{opt_var}.value)) {{ {opt_var}.is_some = true; }}"
            );
            let _ = writeln!(out, "    {dst_expr} = {opt_var};");
            Ok(None)
        }
        "copy" => {
            let m = ctx.lower_operand_expr_cur(
                &args.first().ok_or("Map.copy missing self")?.operand,
                None,
                call_span,
                out,
                "    ",
            )?;
            let _ = writeln!(out, "    {dst_expr} = faro_map_copy({m});");
            Ok(None)
        }
        _ => Err(format!("unknown Map method `{method}`")),
    }
}

fn store_elem_ty(ty: &Ty) -> Result<Ty, String> {
    match normalize_ty(ty) {
        Ty::Named { name, args } if name == "Store" => args
            .first()
            .cloned()
            .ok_or_else(|| "Store<T> missing element type".to_string()),
        other => Err(format!("expected Store<T>, got `{}`", other.display())),
    }
}

fn lower_store_builtin(
    ctx: &mut FnEmitCtx<'_, '_>,
    method: &str,
    args: &[MirArg],
    dst_expr: &str,
    dst_ty: &Ty,
    call_span: &Span,
    out: &mut String,
) -> Result<Option<PreparedCall>, String> {
    match method {
        "new" => {
            let elem_ty = store_elem_ty(dst_ty)?;
            let ops = ensure_elem_ops(ctx.program, ctx.helpers, &elem_ty)?;
            let _ = writeln!(out, "    {dst_expr} = faro_store_new({ops});");
            Ok(None)
        }
        "len" => {
            let s = ctx.lower_operand_expr_cur(
                &args.first().ok_or("Store.len missing self")?.operand,
                None,
                call_span,
                out,
                "    ",
            )?;
            let _ = writeln!(out, "    {dst_expr} = faro_store_len({s});");
            Ok(None)
        }
        "is_empty" => {
            let s = ctx.lower_operand_expr_cur(
                &args.first().ok_or("Store.is_empty missing self")?.operand,
                None,
                call_span,
                out,
                "    ",
            )?;
            let _ = writeln!(out, "    {dst_expr} = (faro_store_len({s}) == 0u);");
            Ok(None)
        }
        "insert" => {
            let self_arg = args.first().ok_or("Store.insert missing self")?;
            let val_arg = args.get(1).ok_or("Store.insert missing value")?;
            let (store_ptr, store_ty) = lower_inout_ptr_arg(ctx, self_arg, call_span, out)?;
            let elem_ty = store_elem_ty(&store_ty)?;
            let elem_c = c_ty_str(ctx.types, &elem_ty)?;
            let val_expr = ctx.lower_operand_expr_cur(
                &val_arg.operand,
                Some(&elem_ty),
                call_span,
                out,
                "    ",
            )?;
            let elem_var = ctx.next_tmp("selem");
            let _ = writeln!(out, "    {elem_c} {elem_var} = {val_expr};");
            let _ = writeln!(
                out,
                "    {dst_expr} = faro_store_insert({store_ptr}, &{elem_var});"
            );
            Ok(None)
        }
        "get" => {
            let self_arg = args.first().ok_or("Store.get missing self")?;
            let h_arg = args.get(1).ok_or("Store.get missing handle")?;
            let self_ty = ctx.resolve_operand_ty_cur(&self_arg.operand)?;
            let elem_ty = store_elem_ty(&self_ty)?;
            let elem_c = c_ty_str(ctx.types, &elem_ty)?;
            let opt_c = c_ty_str(ctx.types, dst_ty)?;
            let returns_ref = named_type_arg(dst_ty, 0).is_some_and(|t| is_ref_type(&t));

            let s_expr =
                ctx.lower_operand_expr_cur(&self_arg.operand, None, call_span, out, "    ")?;
            let h_expr =
                ctx.lower_operand_expr_cur(&h_arg.operand, None, call_span, out, "    ")?;
            let found_var = ctx.next_tmp("sfound");
            let opt_var = ctx.next_tmp("opt");
            let _ = writeln!(
                out,
                "    const {elem_c} *{found_var} = (const {elem_c} *)faro_store_get({s_expr}, {h_expr});"
            );
            let _ = writeln!(out, "    {opt_c} {opt_var} = {{0}};");
            let _ = writeln!(out, "    if ({found_var} != NULL) {{");
            let _ = writeln!(out, "        {opt_var}.is_some = true;");
            if returns_ref {
                let _ = writeln!(out, "        {opt_var}.value = {found_var};");
            } else if let Some(dup_fn) = ctx.types.dup_fn_name(&elem_ty) {
                let _ = writeln!(out, "        {opt_var}.value = {dup_fn}(*{found_var});");
            } else {
                let _ = writeln!(out, "        {opt_var}.value = *{found_var};");
            }
            let _ = writeln!(out, "    }}");
            let _ = writeln!(out, "    {dst_expr} = {opt_var};");
            Ok(None)
        }
        "get_mut" => {
            let self_arg = args.first().ok_or("Store.get_mut missing self")?;
            let h_arg = args.get(1).ok_or("Store.get_mut missing handle")?;
            let (store_ptr, store_ty) = lower_inout_ptr_arg(ctx, self_arg, call_span, out)?;
            let elem_ty = store_elem_ty(&store_ty)?;
            let elem_c = c_ty_str(ctx.types, &elem_ty)?;
            let opt_c = c_ty_str(ctx.types, dst_ty)?;
            let h_expr =
                ctx.lower_operand_expr_cur(&h_arg.operand, None, call_span, out, "    ")?;
            let found_var = ctx.next_tmp("smut");
            let opt_var = ctx.next_tmp("opt");
            let _ = writeln!(
                out,
                "    {elem_c} *{found_var} = ({elem_c} *)faro_store_get_mut({store_ptr}, {h_expr});"
            );
            let _ = writeln!(out, "    {opt_c} {opt_var} = {{0}};");
            let _ = writeln!(out, "    if ({found_var} != NULL) {{");
            let _ = writeln!(out, "        {opt_var}.is_some = true;");
            let _ = writeln!(out, "        {opt_var}.value = {found_var};");
            let _ = writeln!(out, "    }}");
            let _ = writeln!(out, "    {dst_expr} = {opt_var};");
            Ok(None)
        }
        "contains" => {
            let self_arg = args.first().ok_or("Store.contains missing self")?;
            let h_arg = args.get(1).ok_or("Store.contains missing handle")?;
            let s_expr =
                ctx.lower_operand_expr_cur(&self_arg.operand, None, call_span, out, "    ")?;
            let h_expr =
                ctx.lower_operand_expr_cur(&h_arg.operand, None, call_span, out, "    ")?;
            let _ = writeln!(
                out,
                "    {dst_expr} = (faro_store_get({s_expr}, {h_expr}) != NULL);"
            );
            Ok(None)
        }
        "remove" => {
            let self_arg = args.first().ok_or("Store.remove missing self")?;
            let h_arg = args.get(1).ok_or("Store.remove missing handle")?;
            let (store_ptr, store_ty) = lower_inout_ptr_arg(ctx, self_arg, call_span, out)?;
            let elem_ty = store_elem_ty(&store_ty)?;
            let opt_ty = Ty::Named {
                name: "Option".into(),
                args: vec![elem_ty],
            };
            let opt_c = c_ty_str(ctx.types, &opt_ty)?;
            let h_expr =
                ctx.lower_operand_expr_cur(&h_arg.operand, None, call_span, out, "    ")?;
            let opt_var = ctx.next_tmp("opt");
            let _ = writeln!(out, "    {opt_c} {opt_var} = {{0}};");
            let _ = writeln!(
                out,
                "    if (faro_store_remove({store_ptr}, {h_expr}, &{opt_var}.value)) {{ {opt_var}.is_some = true; }}"
            );
            let _ = writeln!(out, "    {dst_expr} = {opt_var};");
            Ok(None)
        }
        "handles" => {
            let self_arg = args.first().ok_or("Store.handles missing self")?;
            let s_expr =
                ctx.lower_operand_expr_cur(&self_arg.operand, None, call_span, out, "    ")?;
            let handle_ty = Ty::Named {
                name: "Handle".into(),
                args: Vec::new(),
            };
            let handle_ops = ensure_elem_ops(ctx.program, ctx.helpers, &handle_ty)?;
            let _ = writeln!(
                out,
                "    {dst_expr} = faro_store_handles({s_expr}, {handle_ops});"
            );
            Ok(None)
        }
        _ => Err(format!("unknown Store method `{method}`")),
    }
}

fn shared_inner_ty(ty: &Ty) -> Result<Ty, String> {
    match normalize_ty(ty) {
        Ty::Named { name, args } if name == "Shared" => args
            .first()
            .cloned()
            .ok_or_else(|| "Shared<T> missing inner type".to_string()),
        other => Err(format!("expected Shared<T>, got `{}`", other.display())),
    }
}

fn lower_shared_builtin(
    ctx: &mut FnEmitCtx<'_, '_>,
    method: &str,
    args: &[MirArg],
    dst_expr: &str,
    dst_ty: &Ty,
    call_span: &Span,
    out: &mut String,
) -> Result<Option<PreparedCall>, String> {
    match method {
        "new" | "try_new" => {
            let val_arg = args.first().ok_or("Shared.new missing value")?;
            let inner_ty = match shared_inner_ty(dst_ty) {
                Ok(t) => t,
                Err(_) => normalize_ty(&ctx.resolve_operand_ty_cur(&val_arg.operand)?),
            };
            let shared_ty = Ty::Named {
                name: "Shared".into(),
                args: vec![inner_ty.clone()],
            };
            let shared_c = c_ty_str(ctx.types, &shared_ty)?;
            let inner_c = c_ty_str(ctx.types, &inner_ty)?;
            let drop_fn = ensure_shared_drop_fn(ctx.helpers, &inner_ty)?;
            let val_expr = ctx.lower_operand_expr_cur(
                &val_arg.operand,
                Some(&inner_ty),
                call_span,
                out,
                "    ",
            )?;
            let val_var = ctx.next_tmp("sh_val");
            let sh_var = ctx.next_tmp("sh");
            let _ = writeln!(out, "    {inner_c} {val_var} = {val_expr};");
            let _ = writeln!(
                out,
                "    {shared_c} {sh_var} = {{ .ptr = faro_shared_new(&{val_var}, sizeof({inner_c}), {drop_fn}) }};"
            );
            if method == "try_new" {
                let err_ty = Ty::Named {
                    name: "AllocErr".into(),
                    args: Vec::new(),
                };
                let res_ty = Ty::Named {
                    name: "Result".into(),
                    args: vec![shared_ty, err_ty.clone()],
                };
                let res_c = c_ty_str(ctx.types, &res_ty)?;
                Ok(Some(PreparedCall {
                    call_expr: format!("(({res_c}){{ .is_ok = true, .u = {{ .ok = {sh_var} }} }})"),
                    ret_ty: res_ty,
                    is_fallible: true,
                    err_ty,
                }))
            } else {
                let _ = writeln!(out, "    {dst_expr} = {sh_var};");
                Ok(None)
            }
        }
        "get" => {
            let self_arg = args.first().ok_or("Shared.get missing self")?;
            let self_ty = ctx.resolve_operand_ty_cur(&self_arg.operand)?;
            let inner_ty = shared_inner_ty(&self_ty)?;
            let inner_c = c_ty_str(ctx.types, &inner_ty)?;
            let s_expr =
                ctx.lower_operand_expr_cur(&self_arg.operand, None, call_span, out, "    ")?;
            if is_ref_type(dst_ty) {
                let _ = writeln!(
                    out,
                    "    {dst_expr} = (const {inner_c} *)faro_shared_get(({s_expr}).ptr);"
                );
            } else {
                let elem_expr = format!("(*(const {inner_c} *)faro_shared_get(({s_expr}).ptr))");
                if let Some(dup_fn) = ctx.types.dup_fn_name(&inner_ty) {
                    let _ = writeln!(out, "    {dst_expr} = {dup_fn}({elem_expr});");
                } else {
                    let _ = writeln!(out, "    {dst_expr} = {elem_expr};");
                }
            }
            Ok(None)
        }
        "copy" => {
            let self_arg = args.first().ok_or("Shared.copy missing self")?;
            let self_ty = ctx.resolve_operand_ty_cur(&self_arg.operand)?;
            let dup_fn = ctx
                .types
                .dup_fn_name(&self_ty)
                .ok_or_else(|| "Shared missing dup helper".to_string())?;
            let s_expr =
                ctx.lower_operand_expr_cur(&self_arg.operand, None, call_span, out, "    ")?;
            let _ = writeln!(out, "    {dst_expr} = {dup_fn}({s_expr});");
            Ok(None)
        }
        "update" => {
            let self_arg = args.first().ok_or("Shared.update missing self")?;
            let cl_arg = args.get(1).ok_or("Shared.update missing closure")?;
            let self_ty = ctx.resolve_operand_ty_cur(&self_arg.operand)?;
            let inner_ty = shared_inner_ty(&self_ty)?;
            let shared_c = c_ty_str(ctx.types, &self_ty)?;
            let inner_c = c_ty_str(ctx.types, &inner_ty)?;
            let drop_fn = ensure_shared_drop_fn(ctx.helpers, &inner_ty)?;

            let s_expr =
                ctx.lower_operand_expr_cur(&self_arg.operand, None, call_span, out, "    ")?;
            let cl_expr =
                ctx.lower_operand_expr_cur(&cl_arg.operand, None, call_span, out, "    ")?;
            let sh_var = ctx.next_tmp("sh");
            let cl_var = ctx.next_tmp("cl");
            let out_var = ctx.next_tmp("sh_out");
            let tmp_var = ctx.next_tmp("sh_tmp");
            let _ = writeln!(out, "    {shared_c} {sh_var} = {s_expr};");
            let _ = writeln!(out, "    FaroClosure {cl_var} = {cl_expr};");
            let _ = writeln!(out, "    {shared_c} {out_var} = {sh_var};");
            let cap_sig = ctx.closure_extra_param_sig();
            let cap_arg = ctx.closure_extra_arg();
            let _ = writeln!(out, "    if (faro_shared_is_unique({sh_var}.ptr)) {{");
            let _ = writeln!(
                out,
                "        ((void (*)(void *, {inner_c} *{cap_sig}))({cl_var}.fn_ptr))({cl_var}.env, ({inner_c} *)({sh_var}.ptr){cap_arg});"
            );
            let _ = writeln!(out, "    }} else {{");
            let src_deref = format!("(*(const {inner_c} *)faro_shared_get({sh_var}.ptr))");
            if let Some(dup_fn) = ctx.types.dup_fn_name(&inner_ty) {
                let _ = writeln!(out, "        {inner_c} {tmp_var} = {dup_fn}({src_deref});");
            } else {
                let _ = writeln!(out, "        {inner_c} {tmp_var} = {src_deref};");
            }
            let _ = writeln!(
                out,
                "        ((void (*)(void *, {inner_c} *{cap_sig}))({cl_var}.fn_ptr))({cl_var}.env, &{tmp_var}{cap_arg});"
            );
            let _ = writeln!(out, "        faro_rc_dec({sh_var}.ptr);");
            let _ = writeln!(
                out,
                "        {out_var}.ptr = faro_shared_new(&{tmp_var}, sizeof({inner_c}), {drop_fn});"
            );
            let _ = writeln!(out, "    }}");
            let _ = writeln!(out, "    {dst_expr} = {out_var};");
            Ok(None)
        }
        _ => Err(format!("unknown Shared method `{method}`")),
    }
}

struct IntMeta {
    suffix: &'static str,
    c_ty: &'static str,
    u_ty: &'static str,
    is_signed: bool,
    min_const: &'static str,
    max_const: &'static str,
}

fn int_meta(prim: PrimTy) -> Option<IntMeta> {
    match prim {
        PrimTy::I8 => Some(IntMeta {
            suffix: "i8",
            c_ty: "int8_t",
            u_ty: "uint8_t",
            is_signed: true,
            min_const: "INT8_MIN",
            max_const: "INT8_MAX",
        }),
        PrimTy::I16 => Some(IntMeta {
            suffix: "i16",
            c_ty: "int16_t",
            u_ty: "uint16_t",
            is_signed: true,
            min_const: "INT16_MIN",
            max_const: "INT16_MAX",
        }),
        PrimTy::I32 => Some(IntMeta {
            suffix: "i32",
            c_ty: "int32_t",
            u_ty: "uint32_t",
            is_signed: true,
            min_const: "INT32_MIN",
            max_const: "INT32_MAX",
        }),
        PrimTy::I64 => Some(IntMeta {
            suffix: "i64",
            c_ty: "int64_t",
            u_ty: "uint64_t",
            is_signed: true,
            min_const: "INT64_MIN",
            max_const: "INT64_MAX",
        }),
        PrimTy::Isize => Some(IntMeta {
            suffix: "isize",
            c_ty: "intptr_t",
            u_ty: "uintptr_t",
            is_signed: true,
            min_const: "INTPTR_MIN",
            max_const: "INTPTR_MAX",
        }),
        PrimTy::U8 => Some(IntMeta {
            suffix: "u8",
            c_ty: "uint8_t",
            u_ty: "uint8_t",
            is_signed: false,
            min_const: "((uint8_t)0u)",
            max_const: "UINT8_MAX",
        }),
        PrimTy::U16 => Some(IntMeta {
            suffix: "u16",
            c_ty: "uint16_t",
            u_ty: "uint16_t",
            is_signed: false,
            min_const: "((uint16_t)0u)",
            max_const: "UINT16_MAX",
        }),
        PrimTy::U32 => Some(IntMeta {
            suffix: "u32",
            c_ty: "uint32_t",
            u_ty: "uint32_t",
            is_signed: false,
            min_const: "UINT32_C(0)",
            max_const: "UINT32_MAX",
        }),
        PrimTy::U64 => Some(IntMeta {
            suffix: "u64",
            c_ty: "uint64_t",
            u_ty: "uint64_t",
            is_signed: false,
            min_const: "UINT64_C(0)",
            max_const: "UINT64_MAX",
        }),
        PrimTy::Usize => Some(IntMeta {
            suffix: "usize",
            c_ty: "size_t",
            u_ty: "size_t",
            is_signed: false,
            min_const: "((size_t)0u)",
            max_const: "SIZE_MAX",
        }),
        _ => None,
    }
}

fn ensure_prim_method_helper(
    helpers: &mut HelperEmitter<'_>,
    prim: PrimTy,
    method: &str,
) -> Result<String, String> {
    let prim_name = prim.name();
    let key = (prim_name.to_string(), method.to_string());
    let fn_name = format!("faro_{method}_{prim_name}");
    if !helpers.emitted_int_methods.insert(key) {
        return Ok(fn_name);
    }

    if matches!(method, "min" | "max") {
        let c_ty = c_ty_str(helpers.types, &Ty::Prim(prim))?;
        let cmp = if method == "min" { "<" } else { ">" };
        let _ = writeln!(
            helpers.decls,
            "FARO_MAYBE_UNUSED static inline {c_ty} {fn_name}({c_ty} a, {c_ty} b) {{\n\
             \x20   return (a {cmp} b) ? a : b;\n\
             }}\n"
        );
        return Ok(fn_name);
    }

    let meta = int_meta(prim)
        .ok_or_else(|| format!("integer method `{method}` unsupported on `{prim_name}`"))?;
    let t = meta.c_ty;
    let u = meta.u_ty;
    let t_min = meta.min_const;
    let t_max = meta.max_const;

    match method {
        "wrapping_add" => {
            let _ = writeln!(
                helpers.decls,
                "FARO_MAYBE_UNUSED static inline {t} {fn_name}({t} a, {t} b) {{\n\
                 \x20   return ({t})(({u})a + ({u})b);\n\
                 }}\n"
            );
        }
        "wrapping_sub" => {
            let _ = writeln!(
                helpers.decls,
                "FARO_MAYBE_UNUSED static inline {t} {fn_name}({t} a, {t} b) {{\n\
                 \x20   return ({t})(({u})a - ({u})b);\n\
                 }}\n"
            );
        }
        "wrapping_mul" => {
            let mul_u = if matches!(prim, PrimTy::Isize | PrimTy::Usize) {
                "size_t"
            } else {
                "uint64_t"
            };
            let _ = writeln!(
                helpers.decls,
                "FARO_MAYBE_UNUSED static inline {t} {fn_name}({t} a, {t} b) {{\n\
                 \x20   return ({t})(({u})(({mul_u})({u})a * ({mul_u})({u})b));\n\
                 }}\n"
            );
        }
        "saturating_add" => {
            if meta.is_signed {
                let _ = writeln!(
                    helpers.decls,
                    "FARO_MAYBE_UNUSED static inline {t} {fn_name}({t} a, {t} b) {{\n\
                     \x20   if (b > 0 && a > ({t_max}) - b) {{ return {t_max}; }}\n\
                     \x20   if (b < 0 && a < ({t_min}) - b) {{ return {t_min}; }}\n\
                     \x20   return ({t})(a + b);\n\
                     }}\n"
                );
            } else {
                let _ = writeln!(
                    helpers.decls,
                    "FARO_MAYBE_UNUSED static inline {t} {fn_name}({t} a, {t} b) {{\n\
                     \x20   if (a > ({t_max}) - b) {{ return {t_max}; }}\n\
                     \x20   return ({t})(a + b);\n\
                     }}\n"
                );
            }
        }
        "saturating_sub" => {
            if meta.is_signed {
                let _ = writeln!(
                    helpers.decls,
                    "FARO_MAYBE_UNUSED static inline {t} {fn_name}({t} a, {t} b) {{\n\
                     \x20   if (b < 0 && a > ({t_max}) + b) {{ return {t_max}; }}\n\
                     \x20   if (b > 0 && a < ({t_min}) + b) {{ return {t_min}; }}\n\
                     \x20   return ({t})(a - b);\n\
                     }}\n"
                );
            } else {
                let _ = writeln!(
                    helpers.decls,
                    "FARO_MAYBE_UNUSED static inline {t} {fn_name}({t} a, {t} b) {{\n\
                     \x20   if (a < b) {{ return ({t})0; }}\n\
                     \x20   return ({t})(a - b);\n\
                     }}\n"
                );
            }
        }
        "saturating_mul" => {
            if meta.is_signed {
                let _ = writeln!(
                    helpers.decls,
                    "FARO_MAYBE_UNUSED static inline {t} {fn_name}({t} a, {t} b) {{\n\
                     \x20   if (a == 0 || b == 0) {{ return ({t})0; }}\n\
                     \x20   if (a > 0) {{\n\
                     \x20       if (b > 0) {{ if (a > ({t_max}) / b) {{ return {t_max}; }} }}\n\
                     \x20       else {{ if (b < ({t_min}) / a) {{ return {t_min}; }} }}\n\
                     \x20   }} else {{\n\
                     \x20       if (b > 0) {{ if (a < ({t_min}) / b) {{ return {t_min}; }} }}\n\
                     \x20       else {{ if (b < ({t_max}) / a) {{ return {t_max}; }} }}\n\
                     \x20   }}\n\
                     \x20   return ({t})(a * b);\n\
                     }}\n"
                );
            } else {
                let mul_u = if matches!(prim, PrimTy::Usize) {
                    "size_t"
                } else {
                    "uint64_t"
                };
                let _ = writeln!(
                    helpers.decls,
                    "FARO_MAYBE_UNUSED static inline {t} {fn_name}({t} a, {t} b) {{\n\
                     \x20   if (b != 0 && a > ({t_max}) / b) {{ return {t_max}; }}\n\
                     \x20   return ({t})(({mul_u})a * ({mul_u})b);\n\
                     }}\n"
                );
            }
        }
        "checked_add" => {
            let opt_ty = Ty::Named {
                name: "Option".into(),
                args: vec![Ty::Prim(prim)],
            };
            let opt_c = c_ty_str(helpers.types, &opt_ty)?;
            if meta.is_signed {
                let _ = writeln!(
                    helpers.decls,
                    "FARO_MAYBE_UNUSED static inline {opt_c} {fn_name}({t} a, {t} b) {{\n\
                     \x20   {opt_c} out = {{0}};\n\
                     \x20   if ((b > 0 && a > ({t_max}) - b) || (b < 0 && a < ({t_min}) - b)) {{ return out; }}\n\
                     \x20   out.is_some = true; out.value = ({t})(a + b); return out;\n\
                     }}\n"
                );
            } else {
                let _ = writeln!(
                    helpers.decls,
                    "FARO_MAYBE_UNUSED static inline {opt_c} {fn_name}({t} a, {t} b) {{\n\
                     \x20   {opt_c} out = {{0}};\n\
                     \x20   if (a > ({t_max}) - b) {{ return out; }}\n\
                     \x20   out.is_some = true; out.value = ({t})(a + b); return out;\n\
                     }}\n"
                );
            }
        }
        "checked_sub" => {
            let opt_ty = Ty::Named {
                name: "Option".into(),
                args: vec![Ty::Prim(prim)],
            };
            let opt_c = c_ty_str(helpers.types, &opt_ty)?;
            if meta.is_signed {
                let _ = writeln!(
                    helpers.decls,
                    "FARO_MAYBE_UNUSED static inline {opt_c} {fn_name}({t} a, {t} b) {{\n\
                     \x20   {opt_c} out = {{0}};\n\
                     \x20   if ((b < 0 && a > ({t_max}) + b) || (b > 0 && a < ({t_min}) + b)) {{ return out; }}\n\
                     \x20   out.is_some = true; out.value = ({t})(a - b); return out;\n\
                     }}\n"
                );
            } else {
                let _ = writeln!(
                    helpers.decls,
                    "FARO_MAYBE_UNUSED static inline {opt_c} {fn_name}({t} a, {t} b) {{\n\
                     \x20   {opt_c} out = {{0}};\n\
                     \x20   if (a < b) {{ return out; }}\n\
                     \x20   out.is_some = true; out.value = ({t})(a - b); return out;\n\
                     }}\n"
                );
            }
        }
        "checked_mul" => {
            let opt_ty = Ty::Named {
                name: "Option".into(),
                args: vec![Ty::Prim(prim)],
            };
            let opt_c = c_ty_str(helpers.types, &opt_ty)?;
            if meta.is_signed {
                let _ = writeln!(
                    helpers.decls,
                    "FARO_MAYBE_UNUSED static inline {opt_c} {fn_name}({t} a, {t} b) {{\n\
                     \x20   {opt_c} out = {{0}};\n\
                     \x20   if (a == 0 || b == 0) {{ out.is_some = true; out.value = ({t})0; return out; }}\n\
                     \x20   if (a > 0) {{\n\
                     \x20       if (b > 0) {{ if (a > ({t_max}) / b) {{ return out; }} }}\n\
                     \x20       else {{ if (b < ({t_min}) / a) {{ return out; }} }}\n\
                     \x20   }} else {{\n\
                     \x20       if (b > 0) {{ if (a < ({t_min}) / b) {{ return out; }} }}\n\
                     \x20       else {{ if (b < ({t_max}) / a) {{ return out; }} }}\n\
                     \x20   }}\n\
                     \x20   out.is_some = true; out.value = ({t})(a * b); return out;\n\
                     }}\n"
                );
            } else {
                let mul_u = if matches!(prim, PrimTy::Usize) {
                    "size_t"
                } else {
                    "uint64_t"
                };
                let _ = writeln!(
                    helpers.decls,
                    "FARO_MAYBE_UNUSED static inline {opt_c} {fn_name}({t} a, {t} b) {{\n\
                     \x20   {opt_c} out = {{0}};\n\
                     \x20   if (b != 0 && a > ({t_max}) / b) {{ return out; }}\n\
                     \x20   out.is_some = true; out.value = ({t})(({mul_u})a * ({mul_u})b); return out;\n\
                     }}\n"
                );
            }
        }
        "abs" => {
            if !meta.is_signed {
                let _ = writeln!(
                    helpers.decls,
                    "FARO_MAYBE_UNUSED static inline {t} {fn_name}({t} a, const char *file, uint32_t offset) {{\n\
                     \x20   (void)file; (void)offset;\n\
                     \x20   return a;\n\
                     }}\n"
                );
            } else {
                let neg_fn = format!("faro_neg_{}", meta.suffix);
                let _ = writeln!(
                    helpers.decls,
                    "FARO_MAYBE_UNUSED static inline {t} {fn_name}({t} a, const char *file, uint32_t offset) {{\n\
                     \x20   return a < 0 ? {neg_fn}(a, file, offset) : a;\n\
                     }}\n"
                );
            }
        }
        _ => return Err(format!("unknown primitive method `{prim_name}.{method}`")),
    }
    Ok(fn_name)
}

fn lower_prim_builtin(
    ctx: &mut FnEmitCtx<'_, '_>,
    target: &str,
    method: &str,
    args: &[MirArg],
    dst_expr: &str,
    call_span: &Span,
    out: &mut String,
) -> Result<Option<PreparedCall>, String> {
    let prim =
        prim_from_name(target).ok_or_else(|| format!("unknown primitive target `{target}`"))?;

    if method == "to_string" {
        if ctx.freestanding {
            return Err(format!(
                "{target}.to_string requires Alloc and is not available in freestanding mode"
            ));
        }
        let val = ctx.lower_operand_expr_cur(
            &args.first().ok_or("to_string missing self")?.operand,
            None,
            call_span,
            out,
            "    ",
        )?;
        let expr = match prim {
            PrimTy::I8 | PrimTy::I16 | PrimTy::I32 | PrimTy::I64 | PrimTy::Isize => {
                format!("faro_str_from_i64((int64_t)({val}))")
            }
            PrimTy::U8 | PrimTy::U16 | PrimTy::U32 | PrimTy::U64 | PrimTy::Usize => {
                format!("faro_str_from_u64((uint64_t)({val}))")
            }
            PrimTy::Bool => {
                format!(
                    "(({val}) ? faro_str_static(\"true\", 4u) : faro_str_static(\"false\", 5u))"
                )
            }
            PrimTy::Char => format!("faro_str_from_char((uint32_t)({val}))"),
            PrimTy::F32 => format!("faro_str_from_f32((float)({val}))"),
            PrimTy::F64 => format!("faro_str_from_f64((double)({val}))"),
            _ => return Err(format!("to_string unsupported on `{target}`")),
        };
        let _ = writeln!(out, "    {dst_expr} = {expr};");
        return Ok(None);
    }

    if let Some(src_name) = method.strip_prefix("from_") {
        let _ = prim_from_name(src_name)
            .ok_or_else(|| format!("unsupported conversion `{target}.{method}`"))?;
        let target_c = c_ty_str(ctx.types, &Ty::Prim(prim))?;
        let val = ctx.lower_operand_expr_cur(
            &args.first().ok_or("from_* missing value")?.operand,
            None,
            call_span,
            out,
            "    ",
        )?;
        let _ = writeln!(out, "    {dst_expr} = (({target_c})({val}));");
        return Ok(None);
    }

    if method == "abs" {
        let a = ctx.lower_operand_expr_cur(
            &args.first().ok_or("abs missing self")?.operand,
            None,
            call_span,
            out,
            "    ",
        )?;
        match prim {
            PrimTy::F32 => {
                if ctx.freestanding {
                    let _ = writeln!(out, "    {dst_expr} = (({a}) < 0.0f ? -({a}) : ({a}));");
                } else {
                    let _ = writeln!(out, "    {dst_expr} = fabsf({a});");
                }
            }
            PrimTy::F64 => {
                if ctx.freestanding {
                    let _ = writeln!(out, "    {dst_expr} = (({a}) < 0.0 ? -({a}) : ({a}));");
                } else {
                    let _ = writeln!(out, "    {dst_expr} = fabs({a});");
                }
            }
            _ => {
                let file_lit = c_string_literal(&call_span.file);
                let offset = call_span.start as u32;
                let helper = ensure_prim_method_helper(ctx.helpers, prim, "abs")?;
                let _ = writeln!(
                    out,
                    "    {dst_expr} = {helper}({a}, {file_lit}, {offset}u);"
                );
            }
        }
        return Ok(None);
    }

    match method {
        "min" | "max" | "wrapping_add" | "wrapping_sub" | "wrapping_mul" | "saturating_add"
        | "saturating_sub" | "saturating_mul" | "checked_add" | "checked_sub" | "checked_mul" => {
            let a = ctx.lower_operand_expr_cur(
                &args.first().ok_or("missing lhs")?.operand,
                None,
                call_span,
                out,
                "    ",
            )?;
            let b = ctx.lower_operand_expr_cur(
                &args.get(1).ok_or("missing rhs")?.operand,
                None,
                call_span,
                out,
                "    ",
            )?;
            let helper = ensure_prim_method_helper(ctx.helpers, prim, method)?;
            let _ = writeln!(out, "    {dst_expr} = {helper}({a}, {b});");
            Ok(None)
        }
        _ => Err(format!("unknown primitive method `{target}.{method}`")),
    }
}

fn ensure_atomic_ordering_helper(helpers: &mut HelperEmitter<'_>) {
    if !helpers.emitted_atomic_ordering {
        helpers.emitted_atomic_ordering = true;
        helpers.decls.push_str(
            "FARO_MAYBE_UNUSED static inline memory_order faro_map_ordering(int ord) {\n\
             \x20   switch (ord) {\n\
             \x20       case 0: return memory_order_relaxed;\n\
             \x20       case 1: return memory_order_acquire;\n\
             \x20       case 2: return memory_order_release;\n\
             \x20       case 3: return memory_order_acq_rel;\n\
             \x20       default: return memory_order_seq_cst;\n\
             \x20   }\n\
             }\n\n",
        );
    }
}

fn lower_atomic_builtin(
    ctx: &mut FnEmitCtx<'_, '_>,
    method: &str,
    args: &[MirArg],
    dst_expr: &str,
    dst_ty: &Ty,
    call_span: &Span,
    out: &mut String,
) -> Result<Option<PreparedCall>, String> {
    match method {
        "new" => {
            let val_arg = args.first().ok_or("Atomic.new missing value")?;
            let inner_ty = named_type_arg(dst_ty, 0).unwrap_or_else(|| {
                ctx.resolve_operand_ty_cur(&val_arg.operand)
                    .unwrap_or(Ty::Prim(PrimTy::U64))
            });
            let inner_c = c_ty_str(ctx.types, &inner_ty)?;
            let val_expr = ctx.lower_operand_expr_cur(
                &val_arg.operand,
                Some(&inner_ty),
                call_span,
                out,
                "    ",
            )?;
            let _ = writeln!(
                out,
                "    atomic_init(&({dst_expr}), ({inner_c})({val_expr}));"
            );
            Ok(None)
        }
        "load" => {
            let self_arg = args.first().ok_or("Atomic.load missing self")?;
            let ord_arg = args.get(1).ok_or("Atomic.load missing ordering")?;
            let (ptr_expr, _) = ctx.lower_atomic_ptr_arg(self_arg, call_span, out)?;
            ensure_atomic_ordering_helper(ctx.helpers);
            let ord_expr =
                ctx.lower_operand_expr_cur(&ord_arg.operand, None, call_span, out, "    ")?;
            let _ = writeln!(
                out,
                "    {dst_expr} = atomic_load_explicit({ptr_expr}, faro_map_ordering((int)({ord_expr})));"
            );
            Ok(None)
        }
        "store" => {
            let self_arg = args.first().ok_or("Atomic.store missing self")?;
            let val_arg = args.get(1).ok_or("Atomic.store missing value")?;
            let ord_arg = args.get(2).ok_or("Atomic.store missing ordering")?;
            let (ptr_expr, recv_ty) = ctx.lower_atomic_ptr_arg(self_arg, call_span, out)?;
            let inner_ty = named_type_arg(&recv_ty, 0).unwrap_or(Ty::Prim(PrimTy::U64));
            let inner_c = c_ty_str(ctx.types, &inner_ty)?;
            ensure_atomic_ordering_helper(ctx.helpers);
            let val_expr = ctx.lower_operand_expr_cur(
                &val_arg.operand,
                Some(&inner_ty),
                call_span,
                out,
                "    ",
            )?;
            let ord_expr =
                ctx.lower_operand_expr_cur(&ord_arg.operand, None, call_span, out, "    ")?;
            let _ = writeln!(
                out,
                "    atomic_store_explicit({ptr_expr}, ({inner_c})({val_expr}), faro_map_ordering((int)({ord_expr})));"
            );
            let _ = writeln!(out, "    {dst_expr} = ((FaroUnit){{0}});");
            Ok(None)
        }
        "fetch_add" | "fetch_sub" | "swap" => {
            let self_arg = args
                .first()
                .ok_or_else(|| format!("Atomic.{method} missing self"))?;
            let val_arg = args
                .get(1)
                .ok_or_else(|| format!("Atomic.{method} missing value"))?;
            let ord_arg = args
                .get(2)
                .ok_or_else(|| format!("Atomic.{method} missing ordering"))?;
            let (ptr_expr, recv_ty) = ctx.lower_atomic_ptr_arg(self_arg, call_span, out)?;
            let inner_ty = named_type_arg(&recv_ty, 0).unwrap_or(Ty::Prim(PrimTy::U64));
            let inner_c = c_ty_str(ctx.types, &inner_ty)?;
            ensure_atomic_ordering_helper(ctx.helpers);
            let val_expr = ctx.lower_operand_expr_cur(
                &val_arg.operand,
                Some(&inner_ty),
                call_span,
                out,
                "    ",
            )?;
            let ord_expr =
                ctx.lower_operand_expr_cur(&ord_arg.operand, None, call_span, out, "    ")?;
            let c_atomic_fn = match method {
                "fetch_add" => "atomic_fetch_add_explicit",
                "fetch_sub" => "atomic_fetch_sub_explicit",
                "swap" => "atomic_exchange_explicit",
                _ => unreachable!(),
            };
            let _ = writeln!(
                out,
                "    {dst_expr} = {c_atomic_fn}({ptr_expr}, ({inner_c})({val_expr}), faro_map_ordering((int)({ord_expr})));"
            );
            Ok(None)
        }
        "compare_exchange" => {
            let self_arg = args.first().ok_or("Atomic.compare_exchange missing self")?;
            let cur_arg = args
                .get(1)
                .ok_or("Atomic.compare_exchange missing current")?;
            let new_arg = args.get(2).ok_or("Atomic.compare_exchange missing new")?;
            let succ_arg = args
                .get(3)
                .ok_or("Atomic.compare_exchange missing success ordering")?;
            let fail_arg = args
                .get(4)
                .ok_or("Atomic.compare_exchange missing failure ordering")?;
            let (ptr_expr, recv_ty) = ctx.lower_atomic_ptr_arg(self_arg, call_span, out)?;
            let inner_ty = named_type_arg(&recv_ty, 0).unwrap_or(Ty::Prim(PrimTy::U64));
            let inner_c = c_ty_str(ctx.types, &inner_ty)?;
            ensure_atomic_ordering_helper(ctx.helpers);
            let cur_expr = ctx.lower_operand_expr_cur(
                &cur_arg.operand,
                Some(&inner_ty),
                call_span,
                out,
                "    ",
            )?;
            let new_expr = ctx.lower_operand_expr_cur(
                &new_arg.operand,
                Some(&inner_ty),
                call_span,
                out,
                "    ",
            )?;
            let succ_expr =
                ctx.lower_operand_expr_cur(&succ_arg.operand, None, call_span, out, "    ")?;
            let fail_expr =
                ctx.lower_operand_expr_cur(&fail_arg.operand, None, call_span, out, "    ")?;
            let exp_var = ctx.next_tmp("cas_exp");
            let _ = writeln!(out, "    {inner_c} {exp_var} = ({inner_c})({cur_expr});");
            let cas_call = format!(
                "atomic_compare_exchange_strong_explicit({ptr_expr}, &{exp_var}, ({inner_c})({new_expr}), faro_map_ordering((int)({succ_expr})), faro_map_ordering((int)({fail_expr})))"
            );
            if matches!(normalize_ty(dst_ty), Ty::Named { name, .. } if name == "Result") {
                let res_c = c_ty_str(ctx.types, dst_ty)?;
                let ok_var = ctx.next_tmp("cas_ok");
                let res_var = ctx.next_tmp("cas_res");
                let _ = writeln!(out, "    bool {ok_var} = {cas_call};");
                let _ = writeln!(out, "    {res_c} {res_var} = {{0}};");
                let _ = writeln!(out, "    {res_var}.is_ok = {ok_var};");
                let _ = writeln!(
                    out,
                    "    if ({ok_var}) {{ {res_var}.u.ok = {exp_var}; }} else {{ {res_var}.u.err = {exp_var}; }}"
                );
                let _ = writeln!(out, "    {dst_expr} = {res_var};");
            } else {
                let _ = writeln!(out, "    {dst_expr} = {cas_call};");
            }
            Ok(None)
        }
        _ => Err(format!("unknown Atomic method `{method}`")),
    }
}

fn lower_volatile_builtin(
    ctx: &mut FnEmitCtx<'_, '_>,
    method: &str,
    args: &[MirArg],
    dst_expr: &str,
    dst_ty: &Ty,
    call_span: &Span,
    out: &mut String,
) -> Result<Option<PreparedCall>, String> {
    let self_arg = args
        .first()
        .ok_or_else(|| format!("Volatile.{method} missing self"))?;
    let (place_expr, place_ty) = if let Some(p) = &self_arg.inout_place {
        ctx.lower_place_expr_cur_mut(p, call_span, out, "    ")?
    } else if let Operand::Copy(p) | Operand::Move(p) = &self_arg.operand {
        ctx.lower_place_expr_cur_mut(p, call_span, out, "    ")?
    } else {
        return Err(format!(
            "Volatile.{method} requires an addressable Volatile register place"
        ));
    };
    let inner_ty = named_type_arg(&place_ty, 0).unwrap_or_else(|| dst_ty.clone());
    let inner_c = c_ty_str(ctx.types, &inner_ty)?;
    match method {
        "read" => {
            let _ = writeln!(
                out,
                "    {dst_expr} = (*(volatile {inner_c} *)&({place_expr}));"
            );
            Ok(None)
        }
        "write" => {
            let val_arg = args.get(1).ok_or("Volatile.write missing value")?;
            let val_expr = ctx.lower_operand_expr_cur(
                &val_arg.operand,
                Some(&inner_ty),
                call_span,
                out,
                "    ",
            )?;
            let _ = writeln!(
                out,
                "    (*(volatile {inner_c} *)&({place_expr})) = ({inner_c})({val_expr});"
            );
            let _ = writeln!(out, "    {dst_expr} = ((FaroUnit){{0}});");
            Ok(None)
        }
        _ => Err(format!("unknown Volatile method `{method}`")),
    }
}

fn lower_extern_builtin(
    ctx: &mut FnEmitCtx<'_, '_>,
    method: &str,
    args: &[MirArg],
    dst_expr: &str,
    dst_ty: &Ty,
    call_span: &Span,
    out: &mut String,
) -> Result<Option<PreparedCall>, String> {
    let ext = ctx
        .program
        .extern_fns
        .iter()
        .find(|e| e.name == method)
        .cloned()
        .ok_or_else(|| format!("undeclared extern function `{method}`"))?;
    let mut c_args = Vec::with_capacity(args.len());
    for (idx, arg) in args.iter().enumerate() {
        let (mode, expected_ty) = ext
            .params
            .get(idx)
            .map(|(_, m, t)| (*m, Some(t.clone())))
            .unwrap_or((ParamMode::Borrow, None));
        if let Some(inout_place) = &arg.inout_place {
            let (p_expr, _) = ctx.lower_place_expr_cur_mut(inout_place, call_span, out, "    ")?;
            c_args.push(format!("(&({p_expr}))"));
        } else if mode == ParamMode::Inout {
            let arg_expr = ctx.lower_operand_expr_cur(
                &arg.operand,
                expected_ty.as_ref(),
                call_span,
                out,
                "    ",
            )?;
            let arg_ty = ctx.resolve_operand_ty_cur(&arg.operand)?;
            let c_arg_ty = c_ty_str(ctx.types, &arg_ty)?;
            let tmp = ctx.next_tmp("ext_inout");
            let _ = writeln!(out, "    {c_arg_ty} {tmp} = {arg_expr};");
            c_args.push(format!("(&{tmp})"));
        } else {
            let arg_expr = ctx.lower_operand_expr_cur(
                &arg.operand,
                expected_ty.as_ref(),
                call_span,
                out,
                "    ",
            )?;
            c_args.push(arg_expr);
        }
    }
    let call_expr = format!("{method}({})", c_args.join(", "));
    if matches!(ext.ret_ty, Ty::Prim(PrimTy::Unit | PrimTy::Never))
        || matches!(dst_ty, Ty::Prim(PrimTy::Unit | PrimTy::Never))
    {
        if matches!(ext.ret_ty, Ty::Prim(PrimTy::Unit | PrimTy::Never)) {
            let _ = writeln!(out, "    {call_expr};");
        } else {
            let _ = writeln!(out, "    (void){call_expr};");
        }
        let _ = writeln!(out, "    {dst_expr} = ((FaroUnit){{0}});");
    } else {
        let _ = writeln!(out, "    {dst_expr} = {call_expr};");
    }
    Ok(None)
}

fn trace_closure_fn_id(func: &MirFn, mut local: LocalId) -> Option<MirFnId> {
    let mut visited = BTreeSet::new();
    while visited.insert(local) {
        let mut found_closure: Option<MirFnId> = None;
        let mut found_alias: Option<LocalId> = None;
        let mut multiple = false;
        for bb in &func.blocks {
            for stmt in &bb.stmts {
                if let MirStmt::Assign(dst, rv) = stmt {
                    if dst.local == local && dst.projections.is_empty() {
                        match rv {
                            Rvalue::Closure { fn_id, .. } => {
                                if found_closure.is_some() || found_alias.is_some() {
                                    multiple = true;
                                }
                                found_closure = Some(*fn_id);
                            }
                            Rvalue::Use(Operand::Copy(src) | Operand::Move(src))
                                if src.projections.is_empty() =>
                            {
                                if found_closure.is_some() || found_alias.is_some() {
                                    multiple = true;
                                }
                                found_alias = Some(src.local);
                            }
                            _ => {
                                multiple = true;
                            }
                        }
                    }
                }
            }
        }
        if multiple {
            return None;
        }
        if let Some(fid) = found_closure {
            return Some(fid);
        }
        local = found_alias?;
    }
    None
}

fn resolve_closure_ret_info(
    ctx: &FnEmitCtx<'_, '_>,
    op: &Operand,
    fallback_ret_ty: &Ty,
) -> Result<(Ty, bool, Ty), String> {
    let (ret_ty, is_fallible) = match op {
        Operand::Const(MirConst::FnRef(cid)) => {
            let cf = ctx
                .program
                .get_fn(*cid)
                .ok_or_else(|| format!("missing closure fn {cid}"))?;
            (ctx.type_info.fn_c_ret_ty(cf), cf.is_fallible)
        }
        _ => {
            let op_ty = normalize_ty(&ctx.resolve_operand_ty_cur(op)?);
            if let Ty::Fn { ret, .. } = op_ty {
                (ret_ty_for_fn_ty(&ret), !ret.errors.is_empty())
            } else if let Some(cid) = match op {
                Operand::Copy(p) | Operand::Move(p) if p.projections.is_empty() => {
                    trace_closure_fn_id(ctx.func, p.local)
                }
                _ => None,
            } {
                let cf = ctx
                    .program
                    .get_fn(cid)
                    .ok_or_else(|| format!("missing closure fn {cid}"))?;
                (ctx.type_info.fn_c_ret_ty(cf), cf.is_fallible)
            } else {
                (normalize_ty(fallback_ret_ty), false)
            }
        }
    };
    let err_ty = match &ret_ty {
        Ty::Named { name, args } if name == "Result" && args.len() >= 2 => args[1].clone(),
        _ => Ty::Prim(PrimTy::Unit),
    };
    Ok((ret_ty, is_fallible, err_ty))
}

fn ensure_task_box_helper(helpers: &mut HelperEmitter<'_>, has_caps: bool) {
    if helpers.emitted_task_box {
        return;
    }
    helpers.emitted_task_box = true;
    helpers
        .decls
        .push_str("typedef struct FaroTaskBox {\n    FaroClosure cl;\n");
    if has_caps {
        helpers.decls.push_str("    struct FaroCapCtx *caps;\n");
    }
    helpers.decls.push_str(
        "} FaroTaskBox;\n\n\
         FARO_MAYBE_UNUSED static void faro_task_box_drop(void *payload) {\n\
         \x20   FaroTaskBox *box = (FaroTaskBox *)payload;\n\
         \x20   faro_drop_FaroClosure(box->cl);\n\
         }\n\n",
    );
}

fn ensure_task_tramp_helper(
    helpers: &mut HelperEmitter<'_>,
    ret_ty: &Ty,
    has_caps: bool,
) -> Result<String, String> {
    let ret_norm = normalize_ty(ret_ty);
    let ret_c = c_ty_str(helpers.types, &ret_norm)?;
    let safe_id = mangle_ident(&canonical_elem_type_key(&ret_norm));
    let fn_name = format!("faro_task_tramp_{safe_id}");
    if !helpers.emitted_task_tramps.insert(fn_name.clone()) {
        return Ok(fn_name);
    }
    let cap_sig = if has_caps {
        ", struct FaroCapCtx *"
    } else {
        ""
    };
    let cap_arg = if has_caps { ", box->caps" } else { "" };
    let cleanup = if let Some(drop_fn) = helpers.types.drop_fn_name(&ret_norm) {
        format!("{drop_fn}(ret);")
    } else {
        "(void)ret;".to_string()
    };
    let _ = writeln!(
        helpers.decls,
        "FARO_MAYBE_UNUSED static void {fn_name}(void *raw) {{\n\
         \x20   FaroTaskBox *box = (FaroTaskBox *)raw;\n\
         \x20   {ret_c} ret = (({ret_c} (*)(void *{cap_sig}))(box->cl.fn_ptr))(box->cl.env{cap_arg});\n\
         \x20   {cleanup}\n\
         }}\n"
    );
    Ok(fn_name)
}

fn lower_task_builtin(
    ctx: &mut FnEmitCtx<'_, '_>,
    method: &str,
    args: &[MirArg],
    dst_ty: &Ty,
    call_span: &Span,
    out: &mut String,
) -> Result<Option<PreparedCall>, String> {
    match method {
        "scope" => {
            let body_arg = args.first().ok_or("task.scope missing body closure")?;
            let (ret_ty, is_fallible, err_ty) =
                resolve_closure_ret_info(ctx, &body_arg.operand, dst_ty)?;
            let ret_c = c_ty_str(ctx.types, &ret_ty)?;
            let cl_expr =
                ctx.lower_operand_expr_cur(&body_arg.operand, None, call_span, out, "    ")?;
            let cl_var = ctx.next_tmp("scope_cl");
            let sc_var = ctx.next_tmp("sc");
            let res_var = ctx.next_tmp("scope_res");
            let cap_sig = ctx.closure_extra_param_sig();
            let cap_arg = ctx.closure_extra_arg();
            let _ = writeln!(out, "    FaroClosure {cl_var} = {cl_expr};");
            let _ = writeln!(
                out,
                "    FaroTaskScope *{sc_var} = faro_task_scope_begin();"
            );
            let _ = writeln!(
                out,
                "    {ret_c} {res_var} = (({ret_c} (*)(void *, FaroTaskScope *{cap_sig}))({cl_var}.fn_ptr))({cl_var}.env, {sc_var}{cap_arg});"
            );
            if is_fallible {
                let _ = writeln!(
                    out,
                    "    if (!{res_var}.is_ok) {{ faro_task_scope_cancel({sc_var}); }}"
                );
            }
            let _ = writeln!(out, "    faro_task_scope_end({sc_var});");
            Ok(Some(PreparedCall {
                call_expr: res_var,
                ret_ty,
                is_fallible,
                err_ty,
            }))
        }
        _ => Err(format!("unknown task method `{method}`")),
    }
}

fn lower_task_scope_builtin(
    ctx: &mut FnEmitCtx<'_, '_>,
    method: &str,
    args: &[MirArg],
    dst_expr: &str,
    call_span: &Span,
    out: &mut String,
) -> Result<Option<PreparedCall>, String> {
    match method {
        "spawn" | "spawn_parallel" => {
            let scope_arg = args
                .first()
                .ok_or_else(|| format!("TaskScope.{method} missing scope receiver"))?;
            let task_arg = args
                .get(1)
                .ok_or_else(|| format!("TaskScope.{method} missing task closure"))?;
            let (task_ret_ty, _, _) =
                resolve_closure_ret_info(ctx, &task_arg.operand, &Ty::Prim(PrimTy::Unit))?;
            let has_caps = !ctx.cap_analysis.caps.is_empty();
            ensure_task_box_helper(ctx.helpers, has_caps);
            let tramp_fn = ensure_task_tramp_helper(ctx.helpers, &task_ret_ty, has_caps)?;

            let sc_expr =
                ctx.lower_operand_expr_cur(&scope_arg.operand, None, call_span, out, "    ")?;
            let cl_expr =
                ctx.lower_operand_expr_cur(&task_arg.operand, None, call_span, out, "    ")?;
            let sc_var = ctx.next_tmp("sc");
            let cl_var = ctx.next_tmp("task_cl");
            let box_var = ctx.next_tmp("task_box");
            let _ = writeln!(out, "    FaroTaskScope *{sc_var} = {sc_expr};");
            let _ = writeln!(out, "    FaroClosure {cl_var} = {cl_expr};");
            let _ = writeln!(
                out,
                "    FaroTaskBox *{box_var} = (FaroTaskBox *)faro_rc_alloc(sizeof(FaroTaskBox), FARO_TAG_CLOSURE, faro_task_box_drop);"
            );
            let _ = writeln!(out, "    {box_var}->cl = {cl_var};");
            if has_caps {
                let cap_val = if ctx.cap_analysis.cap_using_fns.contains(&ctx.func.id) {
                    "faro_caps"
                } else {
                    "NULL"
                };
                let _ = writeln!(out, "    {box_var}->caps = {cap_val};");
            }
            if method == "spawn_parallel" {
                let _ = writeln!(
                    out,
                    "    if ({box_var}->cl.mark_mt != NULL) {{ {box_var}->cl.mark_mt({box_var}->cl.env); }} \
                     else if ({box_var}->cl.env != NULL) {{ faro_rc_mark_mt({box_var}->cl.env); }}"
                );
                let _ = writeln!(
                    out,
                    "    faro_task_scope_spawn_parallel({sc_var}, {tramp_fn}, {box_var});"
                );
            } else {
                let _ = writeln!(
                    out,
                    "    faro_task_scope_spawn({sc_var}, {tramp_fn}, {box_var});"
                );
            }
            let _ = writeln!(out, "    {dst_expr} = ((FaroUnit){{0}});");
            Ok(None)
        }
        _ => Err(format!("unknown TaskScope method `{method}`")),
    }
}

//! Standalone C11 ABI header and static-library wrapper exporter (Entry Point A).

use crate::caps::analyze_caps_with_mode;
use crate::codegen::{c_string_literal, emit_c11, CodegenOptions};
use crate::mangle::{is_c11_keyword, mangle_c_export_name, mangle_field_name, mangle_ident};
use crate::rc::{infer_program_type_info, is_result_ty, ProgramTypeInfo};
use crate::types::CTypeRegistry;
use faro_mir::{ContractMode, MirFn, MirFnId, MirProgram, MirStructDef};
use faro_syntax::ast::ParamMode;
use faro_types::ty::{PrimTy, Ty};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::Write as _;

/// Options controlling standalone C11 header and library generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CAbiOptions {
    pub header_guard: String,
    pub lib_prefix: String,
    pub contract_mode: ContractMode,
    pub proven_fns: BTreeSet<MirFnId>,
}

impl Default for CAbiOptions {
    fn default() -> Self {
        Self {
            header_guard: "FARO_ABI_H".to_string(),
            lib_prefix: "faro".to_string(),
            contract_mode: ContractMode::PubOnly,
            proven_fns: BTreeSet::new(),
        }
    }
}

/// Generated standalone C11 header, library implementation source, and exported symbol lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CAbiBundle {
    pub header_h: String,
    pub source_c: String,
    pub exported_fns: Vec<String>,
    pub exported_types: Vec<String>,
}

#[derive(Debug, Clone)]
struct ExportedEnum {
    c_name: String,
    variants: Vec<String>,
}

#[derive(Debug, Clone)]
struct ExportedStruct {
    faro_name: String,
    c_name: String,
    is_repr_c: bool,
    fields: Vec<(String, Ty)>,
}

#[derive(Debug, Clone)]
enum ExportedRet {
    Void,
    Value(Ty),
    Result {
        result_c_name: String,
        ok_ty: Option<Ty>,
        err_ty: Option<Ty>,
    },
}

#[derive(Debug, Clone)]
struct ExportedParam {
    raw_name: String,
    header_c_name: String,
    wrapper_c_name: String,
    mode: ParamMode,
    ty: Ty,
}

#[derive(Debug, Clone)]
struct ExportedFn {
    fn_id: MirFnId,
    c_name: String,
    params: Vec<ExportedParam>,
    ret: ExportedRet,
    uses_caps: bool,
}

/// Emits a standalone public C11 header (`header_h`) and self-contained C11 library
/// implementation (`source_c`, without `main()`) for all C-ABI-compatible `pub` symbols
/// in `program`.
pub fn emit_c_abi_library(program: &MirProgram, opts: &CAbiOptions) -> Result<CAbiBundle, String> {
    let type_info = infer_program_type_info(program);
    let stripped = crate::codegen::strip_proven_contracts(program, &opts.proven_fns);
    let stripped_program = stripped.as_ref();
    let mut internal_types = CTypeRegistry::from_program(stripped_program)?;
    let cap_analysis = analyze_caps_with_mode(stripped_program, opts.contract_mode);
    let emit_cap_ctx = !cap_analysis.caps.is_empty();

    let codegen_out = emit_c11(
        program,
        &CodegenOptions {
            emit_main: false,
            emit_tests: false,
            check_leaks: false,
            contract_mode: opts.contract_mode,
            test_filter: None,
            freestanding: false,
            proven_fns: opts.proven_fns.clone(),
        },
    )?;

    let clean_prefix = normalize_prefix(&opts.lib_prefix);
    let lifecycle_prefix = if clean_prefix.is_empty() {
        "faro".to_string()
    } else {
        clean_prefix.clone()
    };

    let internal_helper_fns = collect_internal_helper_fns(program);

    // 1. Collect eligible pub functions and referenced types.
    let mut candidate_fns = Vec::new();
    let mut referenced_structs = BTreeSet::new();
    let mut referenced_enums = BTreeSet::new();

    for func in &program.fns {
        if !is_export_candidate_fn(program, func, &internal_helper_fns) {
            continue;
        }
        let Some(ret_spec) = classify_export_ret(program, &type_info, func, &clean_prefix) else {
            continue;
        };
        let mut all_params_ok = true;
        for p in &func.params {
            let mut by_val_visiting = BTreeSet::new();
            let mut ptr_visiting = BTreeSet::new();
            if !is_c_abi_value_ty(program, &p.ty, &mut by_val_visiting, &mut ptr_visiting) {
                all_params_ok = false;
                break;
            }
        }
        if !all_params_ok {
            continue;
        }

        // Function is C-ABI-compatible; collect referenced types.
        for p in &func.params {
            collect_referenced_types(
                program,
                &p.ty,
                &mut referenced_structs,
                &mut referenced_enums,
            );
        }
        match &ret_spec {
            ExportedRet::Void => {}
            ExportedRet::Value(ty) => {
                collect_referenced_types(
                    program,
                    ty,
                    &mut referenced_structs,
                    &mut referenced_enums,
                );
            }
            ExportedRet::Result { ok_ty, err_ty, .. } => {
                if let Some(ok) = ok_ty {
                    collect_referenced_types(
                        program,
                        ok,
                        &mut referenced_structs,
                        &mut referenced_enums,
                    );
                }
                if let Some(err) = err_ty {
                    collect_referenced_types(
                        program,
                        err,
                        &mut referenced_structs,
                        &mut referenced_enums,
                    );
                }
            }
        }

        let fn_c_base = mangle_c_export_name(&func.name);
        let c_name = if clean_prefix.is_empty() {
            fn_c_base
        } else {
            format!("{clean_prefix}_{fn_c_base}")
        };
        let uses_caps = emit_cap_ctx && cap_analysis.cap_using_fns.contains(&func.id);

        candidate_fns.push((func, c_name, ret_spec, uses_caps));
    }

    // 2. Also export all pub @repr(C) structs (whose fields are C-ABI-compatible)
    //    and all unit enums in `program`.
    for (name, sdef) in &program.structs {
        if sdef.is_pub && sdef.is_repr_c {
            let mut by_val_visiting = BTreeSet::new();
            let mut ptr_visiting = BTreeSet::new();
            if is_c_abi_struct_def(program, sdef, &mut by_val_visiting, &mut ptr_visiting) {
                collect_referenced_types(
                    program,
                    &Ty::Named {
                        name: name.clone(),
                        args: Vec::new(),
                    },
                    &mut referenced_structs,
                    &mut referenced_enums,
                );
            }
        }
    }
    for name in program.enums.keys() {
        if is_unit_enum_name(program, name) {
            referenced_enums.insert(name.clone());
        }
    }

    // 3. Build unit enum declarations.
    let mut exported_enums = Vec::new();
    let mut exported_enum_c_names = BTreeMap::new();
    for ename in &referenced_enums {
        let variants = enum_variants_for(program, ename)
            .ok_or_else(|| format!("missing variants for unit enum `{ename}`"))?;
        let c_name = mangle_c_export_name(ename);
        if is_reserved_c_abi_type_name(&c_name) {
            return Err(format!(
                "C ABI exported enum `{ename}` (`{c_name}`) collides with reserved runtime/compiler type name"
            ));
        }
        let mut used_vars = HashSet::new();
        let mut var_names = Vec::with_capacity(variants.len());
        for var in &variants {
            let mut v_c = format_enum_enumerator(&c_name, var);
            if !used_vars.insert(v_c.clone()) {
                v_c = format!("{c_name}_{}", mangle_ident(var));
                if !used_vars.insert(v_c.clone()) {
                    return Err(format!(
                        "C ABI enum enumerator collision in `{c_name}` for variant `{var}`"
                    ));
                }
            }
            var_names.push(v_c);
        }
        exported_enum_c_names.insert(ename.clone(), c_name.clone());
        exported_enums.push(ExportedEnum {
            c_name,
            variants: var_names,
        });
    }
    exported_enums.sort_by(|a, b| a.c_name.cmp(&b.c_name));

    // 4. Build struct declarations in topological dependency order.
    let ordered_struct_names = topo_sort_structs(program, &referenced_structs)?;
    let mut exported_structs = Vec::with_capacity(ordered_struct_names.len());
    let mut exported_struct_c_names = BTreeMap::new();
    for sname in ordered_struct_names {
        let sdef = program
            .structs
            .get(&sname)
            .ok_or_else(|| format!("missing struct `{sname}` for C ABI export"))?;
        let c_name = mangle_c_export_name(&sname);
        if is_reserved_c_abi_type_name(&c_name) {
            return Err(format!(
                "C ABI exported struct `{sname}` (`{c_name}`) collides with reserved runtime/compiler type name"
            ));
        }
        exported_struct_c_names.insert(sname.clone(), c_name.clone());
        exported_structs.push(ExportedStruct {
            faro_name: sname,
            c_name,
            is_repr_c: sdef.is_repr_c,
            fields: sdef.fields.clone(),
        });
    }

    // 5. Validate collision freedom across types, lifecycle fns, exported fns, and enumerators,
    //    and finalize function parameter names.
    let mut reserved_type_names: HashSet<String> = HashSet::new();
    for e in &exported_enums {
        if !reserved_type_names.insert(e.c_name.clone()) {
            return Err(format!(
                "C ABI exported type name collision on `{}`",
                e.c_name
            ));
        }
    }
    for s in &exported_structs {
        if !reserved_type_names.insert(s.c_name.clone()) {
            return Err(format!(
                "C ABI exported type name collision on `{}`",
                s.c_name
            ));
        }
    }
    for (_, _, ret_spec, _) in &candidate_fns {
        if let ExportedRet::Result { result_c_name, .. } = ret_spec {
            if is_reserved_c_abi_type_name(result_c_name) {
                return Err(format!(
                    "C ABI exported result type `{result_c_name}` collides with reserved runtime/compiler type name"
                ));
            }
            if !reserved_type_names.insert(result_c_name.clone()) {
                return Err(format!(
                    "C ABI exported result type name collision on `{result_c_name}`"
                ));
            }
        }
    }

    let mut used_fn_symbols = HashSet::new();
    for sym in [
        format!("{lifecycle_prefix}_init"),
        format!("{lifecycle_prefix}_cleanup"),
        format!("{lifecycle_prefix}_live_allocs"),
    ] {
        if reserved_type_names.contains(&sym) {
            return Err(format!(
                "C ABI lifecycle function `{sym}` collides with exported type name"
            ));
        }
        if is_reserved_c_abi_type_name(&sym) || is_c11_keyword(&sym) {
            return Err(format!(
                "C ABI lifecycle function `{sym}` collides with reserved C11/runtime identifier"
            ));
        }
        if !used_fn_symbols.insert(sym.clone()) {
            return Err(format!(
                "C ABI lifecycle function name collision on `{sym}`"
            ));
        }
    }

    let mut exported_fn_list = Vec::with_capacity(candidate_fns.len());
    let mut pending_fns = Vec::with_capacity(candidate_fns.len());
    for (func, c_name, ret_spec, uses_caps) in candidate_fns {
        if !used_fn_symbols.insert(c_name.clone()) {
            return Err(format!(
                "C ABI exported function name collision on `{c_name}`"
            ));
        }
        if reserved_type_names.contains(&c_name) {
            return Err(format!(
                "C ABI exported function `{c_name}` collides with exported type name"
            ));
        }
        if is_reserved_c_abi_type_name(&c_name) {
            return Err(format!(
                "C ABI exported function `{c_name}` collides with reserved runtime/compiler type name"
            ));
        }
        pending_fns.push((func, c_name, ret_spec, uses_caps));
    }

    let mut used_enumerators = HashSet::new();
    for e in &exported_enums {
        for v_c in &e.variants {
            if is_c11_keyword(v_c) {
                return Err(format!(
                    "C ABI enum enumerator `{v_c}` in `{}` collides with C11 keyword",
                    e.c_name
                ));
            }
            if is_reserved_c_abi_type_name(v_c) {
                return Err(format!(
                    "C ABI enum enumerator `{v_c}` in `{}` collides with reserved runtime/compiler type name",
                    e.c_name
                ));
            }
            if reserved_type_names.contains(v_c) {
                return Err(format!(
                    "C ABI enum enumerator `{v_c}` in `{}` collides with exported type name",
                    e.c_name
                ));
            }
            if used_fn_symbols.contains(v_c) {
                return Err(format!(
                    "C ABI enum enumerator `{v_c}` in `{}` collides with exported/lifecycle function name",
                    e.c_name
                ));
            }
            if !used_enumerators.insert(v_c.clone()) {
                return Err(format!(
                    "C ABI enum enumerator `{v_c}` in `{}` collides with another enum enumerator",
                    e.c_name
                ));
            }
        }
    }

    for (func, c_name, ret_spec, uses_caps) in pending_fns {
        let mut used_header_pnames = HashSet::new();
        let mut used_wrapper_pnames = HashSet::new();
        let mut params = Vec::with_capacity(func.params.len());
        for (idx, p) in func.params.iter().enumerate() {
            let mut header_c_name = mangle_c_export_name(&p.name);
            if reserved_type_names.contains(&header_c_name)
                || used_enumerators.contains(&header_c_name)
                || is_reserved_c_abi_type_name(&header_c_name)
                || !used_header_pnames.insert(header_c_name.clone())
            {
                header_c_name = format!("p_{idx}");
                while reserved_type_names.contains(&header_c_name)
                    || used_enumerators.contains(&header_c_name)
                    || is_reserved_c_abi_type_name(&header_c_name)
                    || !used_header_pnames.insert(header_c_name.clone())
                {
                    header_c_name.push('_');
                }
            }

            let mut wrapper_c_name = format!("faro_arg_{idx}");
            while reserved_type_names.contains(&wrapper_c_name)
                || used_enumerators.contains(&wrapper_c_name)
                || is_reserved_c_abi_type_name(&wrapper_c_name)
                || !used_wrapper_pnames.insert(wrapper_c_name.clone())
            {
                wrapper_c_name.push('_');
            }

            params.push(ExportedParam {
                raw_name: p.name.clone(),
                header_c_name,
                wrapper_c_name,
                mode: p.mode,
                ty: p.ty.clone(),
            });
        }

        // Ensure internal result/param types are registered in `internal_types` for lookup.
        let _ = internal_types.c_type(&type_info.fn_c_ret_ty(func));
        for p in &params {
            let _ = internal_types.c_type(&p.ty);
        }

        exported_fn_list.push(ExportedFn {
            fn_id: func.id,
            c_name,
            params,
            ret: ret_spec,
            uses_caps,
        });
    }

    // 6. Emit standalone public C11 header (`header_h`).
    let guard = sanitize_header_guard(&opts.header_guard);
    let mut header_h = String::with_capacity(2048);
    let _ = writeln!(header_h, "#ifndef {guard}");
    let _ = writeln!(header_h, "#define {guard}\n");
    header_h.push_str("#include <stdbool.h>\n");
    header_h.push_str("#include <stddef.h>\n");
    header_h.push_str("#include <stdint.h>\n\n");
    header_h.push_str("#ifdef __cplusplus\nextern \"C\" {\n#endif\n\n");

    let mut exported_types = Vec::new();

    for e in &exported_enums {
        emit_public_unit_enum(&mut header_h, e);
        exported_types.push(e.c_name.clone());
    }

    if !exported_structs.is_empty() {
        for s in &exported_structs {
            let _ = writeln!(header_h, "typedef struct {} {};", s.c_name, s.c_name);
        }
        header_h.push('\n');
    }
    for s in &exported_structs {
        emit_public_struct(
            &mut header_h,
            s,
            &exported_struct_c_names,
            &exported_enum_c_names,
        )?;
        exported_types.push(s.c_name.clone());
    }

    for ef in &exported_fn_list {
        if let ExportedRet::Result {
            result_c_name,
            ok_ty,
            err_ty,
        } = &ef.ret
        {
            emit_public_result_struct(
                &mut header_h,
                result_c_name,
                ok_ty.as_ref(),
                err_ty.as_ref(),
                &exported_struct_c_names,
                &exported_enum_c_names,
            )?;
            exported_types.push(result_c_name.clone());
        }
    }

    let _ = writeln!(header_h, "void {lifecycle_prefix}_init(void);");
    let _ = writeln!(header_h, "void {lifecycle_prefix}_cleanup(void);");
    let _ = writeln!(header_h, "int64_t {lifecycle_prefix}_live_allocs(void);");
    if !exported_fn_list.is_empty() {
        header_h.push('\n');
    }

    let mut exported_fns = Vec::with_capacity(exported_fn_list.len());
    for ef in &exported_fn_list {
        let sig =
            format_public_fn_sig(ef, &exported_struct_c_names, &exported_enum_c_names, false)?;
        let _ = writeln!(header_h, "{sig};");
        exported_fns.push(ef.c_name.clone());
    }

    header_h.push_str("\n#ifdef __cplusplus\n}\n#endif\n\n");
    let _ = writeln!(header_h, "#endif /* {guard} */");

    // 7. Build self-contained library C source (`source_c`).
    let mut source_c = codegen_out.c_source;
    source_c.push_str("\n/* ================================================================ */\n");
    source_c.push_str("/* C ABI public wrappers and lifecycle exports                      */\n");
    source_c.push_str("/* ================================================================ */\n\n");

    for e in &exported_enums {
        emit_public_unit_enum(&mut source_c, e);
    }

    // Emit forward declarations and public definitions ONLY for non-@repr(C) structs
    // (since @repr(C) structs are already defined with the exact same name by `emit_c11`),
    // plus static inline converters.
    let non_repr_c_structs: Vec<&ExportedStruct> =
        exported_structs.iter().filter(|s| !s.is_repr_c).collect();
    if !non_repr_c_structs.is_empty() {
        for s in &non_repr_c_structs {
            let _ = writeln!(source_c, "typedef struct {} {};", s.c_name, s.c_name);
        }
        source_c.push('\n');
    }
    for s in non_repr_c_structs {
        emit_public_struct(
            &mut source_c,
            s,
            &exported_struct_c_names,
            &exported_enum_c_names,
        )?;
        emit_non_repr_c_converters(
            program,
            s,
            &internal_types,
            &exported_struct_c_names,
            &exported_enum_c_names,
            &mut source_c,
        )?;
    }

    for ef in &exported_fn_list {
        if let ExportedRet::Result {
            result_c_name,
            ok_ty,
            err_ty,
        } = &ef.ret
        {
            emit_public_result_struct(
                &mut source_c,
                result_c_name,
                ok_ty.as_ref(),
                err_ty.as_ref(),
                &exported_struct_c_names,
                &exported_enum_c_names,
            )?;
        }
    }

    source_c.push_str("static bool faro_abi_initialized = false;\n\n");
    let _ = writeln!(
        source_c,
        "void {lifecycle_prefix}_init(void) {{\n\
         \x20   if (faro_abi_initialized) {{\n\
         \x20       return;\n\
         \x20   }}\n\
         \x20   faro_drop_globals();\n\
         \x20   faro_rt_reset_stats();\n\
         \x20   faro_init_globals();\n\
         \x20   faro_abi_initialized = true;\n\
         }}\n"
    );
    let _ = writeln!(
        source_c,
        "void {lifecycle_prefix}_cleanup(void) {{\n\
         \x20   faro_drop_globals();\n\
         \x20   faro_abi_initialized = false;\n\
         }}\n"
    );
    let _ = writeln!(
        source_c,
        "int64_t {lifecycle_prefix}_live_allocs(void) {{\n\
         \x20   return faro_rt_live_allocs();\n\
         }}\n"
    );

    for ef in &exported_fn_list {
        emit_c_abi_wrapper_fn(
            program,
            ef,
            &type_info,
            &internal_types,
            &codegen_out.fn_names,
            &exported_struct_c_names,
            &exported_enum_c_names,
            &mut source_c,
        )?;
    }

    Ok(CAbiBundle {
        header_h,
        source_c,
        exported_fns,
        exported_types,
    })
}

fn normalize_prefix(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        String::new()
    } else {
        mangle_c_export_name(trimmed)
    }
}

fn is_reserved_c_abi_type_name(name: &str) -> bool {
    const RESERVED_RT_NAMES: &[&str] = &[
        "FaroUnit",
        "FaroStr",
        "FaroSlice",
        "FaroVec",
        "FaroMap",
        "FaroStore",
        "FaroHandle",
        "FaroClosure",
        "FaroView",
        "FaroTaskScope",
        "FaroRcHeader",
        "FaroDropFn",
        "FaroElemOps",
        "FaroVecInner",
        "FaroMapInner",
        "FaroStoreInner",
        "FaroStoreStats",
        "FaroCapCtx",
    ];
    RESERVED_RT_NAMES.contains(&name) || name.starts_with("FaroT_")
}

fn sanitize_header_guard(raw: &str) -> String {
    let trimmed = raw.trim();
    if !trimmed.is_empty()
        && trimmed.as_bytes()[0].is_ascii_alphabetic()
        && !trimmed.contains("__")
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return trimmed.to_string();
    }
    let mut out = String::from("FARO_H_");
    for b in trimmed.bytes() {
        if b.is_ascii_alphanumeric() {
            out.push((b as char).to_ascii_uppercase());
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    if out == "FARO_H_" {
        out.push_str("ABI_H");
    }
    out
}

fn format_enum_enumerator(enum_c: &str, variant: &str) -> String {
    let is_clean = !enum_c.ends_with('_')
        && !variant.is_empty()
        && variant
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !variant.starts_with('_')
        && !variant.contains("__");
    if is_clean {
        format!("{enum_c}_{variant}")
    } else {
        format!("{enum_c}_{}", mangle_ident(variant))
    }
}

fn collect_internal_helper_fns(program: &MirProgram) -> BTreeSet<MirFnId> {
    let mut helpers = BTreeSet::new();
    for func in &program.fns {
        for c in func
            .requires
            .iter()
            .chain(&func.ensures)
            .chain(&func.onfails)
        {
            helpers.insert(c.eval_fn);
        }
        for cap in &func.old_captures {
            helpers.insert(cap.eval_fn);
        }
    }
    for sdef in program.structs.values() {
        for c in &sdef.invariants {
            helpers.insert(c.eval_fn);
        }
        if let Some(did) = sdef.discard_fn {
            helpers.insert(did);
        }
    }
    for &cid in program.consts.values() {
        helpers.insert(cid);
    }
    for st in &program.statics {
        helpers.insert(st.init_fn);
    }
    for ops in program.cap_impls.values() {
        for &fid in ops.values() {
            helpers.insert(fid);
        }
    }
    helpers
}

fn is_export_candidate_fn(
    program: &MirProgram,
    func: &MirFn,
    internal_helper_fns: &BTreeSet<MirFnId>,
) -> bool {
    func.is_pub
        && !func.is_test
        && !func.is_closure
        && func.owner.is_none()
        && func.impl_trait.is_none()
        && program.entry_main != Some(func.id)
        && func.name != "main"
        && !func.name.starts_with("__")
        && !internal_helper_fns.contains(&func.id)
}

fn is_unit_ty(ty: &Ty) -> bool {
    matches!(ty, Ty::Prim(PrimTy::Unit)) || matches!(ty, Ty::Tuple(elems) if elems.is_empty())
}

fn is_unit_enum_name(program: &MirProgram, name: &str) -> bool {
    if matches!(name, "AllocErr" | "Ordering") {
        return true;
    }
    let Some(variants) = program.enums.get(name) else {
        return false;
    };
    let payloads = program.enum_payloads.get(name);
    !variants.iter().any(|v| {
        payloads
            .and_then(|p| p.get(v))
            .is_some_and(|ts| !ts.is_empty())
    })
}

fn enum_variants_for(program: &MirProgram, name: &str) -> Option<Vec<String>> {
    if name == "AllocErr" {
        return Some(vec!["OutOfMemory".to_string()]);
    }
    if name == "Ordering" {
        return Some(vec![
            "Relaxed".to_string(),
            "Acquire".to_string(),
            "Release".to_string(),
            "AcqRel".to_string(),
            "SeqCst".to_string(),
        ]);
    }
    program.enums.get(name).cloned()
}

fn is_c_abi_prim_value(p: PrimTy) -> bool {
    matches!(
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
            | PrimTy::F32
            | PrimTy::F64
    )
}

fn is_c_abi_pointee_ty(program: &MirProgram, ty: &Ty, ptr_visiting: &mut BTreeSet<String>) -> bool {
    match ty {
        Ty::Prim(p) => is_c_abi_prim_value(*p),
        Ty::IntVar | Ty::FloatVar => true,
        Ty::Named { name, .. } => {
            if let Some(sdef) = program.structs.get(name) {
                if !sdef.is_repr_c {
                    return false;
                }
                if ptr_visiting.contains(name) {
                    return true;
                }
                ptr_visiting.insert(name.clone());
                let mut by_val_visiting = BTreeSet::new();
                let ok = is_c_abi_struct_def(program, sdef, &mut by_val_visiting, ptr_visiting);
                ptr_visiting.remove(name);
                ok
            } else {
                false
            }
        }
        _ => false,
    }
}

fn is_c_abi_struct_def(
    program: &MirProgram,
    sdef: &MirStructDef,
    by_val_visiting: &mut BTreeSet<String>,
    ptr_visiting: &mut BTreeSet<String>,
) -> bool {
    if sdef.is_unique || sdef.discard_fn.is_some() {
        return false;
    }
    if !sdef.is_repr_c && !sdef.is_pub {
        return false;
    }
    if !by_val_visiting.insert(sdef.name.clone()) {
        return false;
    }
    let ok = sdef.fields.iter().all(|(_, fty)| {
        if sdef.is_repr_c {
            // For @repr(C) structs, `emit_c11` uses the exact same field types directly,
            // so fields must also have identical C layout in the standalone header.
            is_c_abi_repr_c_field_ty(program, fty, by_val_visiting, ptr_visiting)
        } else {
            is_c_abi_value_ty(program, fty, by_val_visiting, ptr_visiting)
        }
    });
    by_val_visiting.remove(&sdef.name);
    ok
}

fn is_c_abi_repr_c_field_ty(
    program: &MirProgram,
    ty: &Ty,
    by_val_visiting: &mut BTreeSet<String>,
    ptr_visiting: &mut BTreeSet<String>,
) -> bool {
    match ty {
        Ty::Prim(p) => is_c_abi_prim_value(*p),
        Ty::IntVar | Ty::FloatVar => true,
        Ty::Named { name, args } => match name.as_str() {
            "Ref" | "Ptr" | "MutRef" | "MutPtr" => match args.first() {
                Some(inner) => is_c_abi_pointee_ty(program, inner, ptr_visiting),
                None => true,
            },
            _ => {
                if let Some(sdef) = program.structs.get(name) {
                    sdef.is_repr_c
                        && is_c_abi_struct_def(program, sdef, by_val_visiting, ptr_visiting)
                } else {
                    false
                }
            }
        },
        _ => false,
    }
}

fn is_c_abi_value_ty(
    program: &MirProgram,
    ty: &Ty,
    by_val_visiting: &mut BTreeSet<String>,
    ptr_visiting: &mut BTreeSet<String>,
) -> bool {
    match ty {
        Ty::Prim(p) => is_c_abi_prim_value(*p),
        Ty::IntVar | Ty::FloatVar => true,
        Ty::Named { name, args } => match name.as_str() {
            "Ref" | "Ptr" | "MutRef" | "MutPtr" => match args.first() {
                Some(inner) => is_c_abi_pointee_ty(program, inner, ptr_visiting),
                None => true,
            },
            _ => {
                if is_unit_enum_name(program, name) {
                    true
                } else if let Some(sdef) = program.structs.get(name) {
                    is_c_abi_struct_def(program, sdef, by_val_visiting, ptr_visiting)
                } else {
                    false
                }
            }
        },
        _ => false,
    }
}

fn is_unit_enum_ty(program: &MirProgram, ty: &Ty) -> bool {
    matches!(ty, Ty::Named { name, .. } if is_unit_enum_name(program, name))
}

fn classify_export_ret(
    program: &MirProgram,
    type_info: &ProgramTypeInfo,
    func: &MirFn,
    clean_prefix: &str,
) -> Option<ExportedRet> {
    let ret_ty = type_info.fn_c_ret_ty(func);
    if !func.is_fallible && !is_result_ty(&ret_ty) {
        if is_unit_ty(&ret_ty) {
            return Some(ExportedRet::Void);
        }
        let mut by_val_visiting = BTreeSet::new();
        let mut ptr_visiting = BTreeSet::new();
        if is_c_abi_value_ty(program, &ret_ty, &mut by_val_visiting, &mut ptr_visiting) {
            return Some(ExportedRet::Value(ret_ty));
        }
        return None;
    }

    let Ty::Named { name, args } = &ret_ty else {
        return None;
    };
    if name != "Result" || args.len() < 2 {
        return None;
    }
    let ok_ty_raw = &args[0];
    let err_ty_raw = &args[1];

    let ok_ty = if is_unit_ty(ok_ty_raw) {
        None
    } else {
        let mut by_val_visiting = BTreeSet::new();
        let mut ptr_visiting = BTreeSet::new();
        if !is_c_abi_value_ty(program, ok_ty_raw, &mut by_val_visiting, &mut ptr_visiting) {
            return None;
        }
        Some(ok_ty_raw.clone())
    };

    let err_ty = if is_unit_ty(err_ty_raw) {
        None
    } else if is_unit_enum_ty(program, err_ty_raw) {
        Some(err_ty_raw.clone())
    } else {
        return None;
    };

    let fn_c_base = mangle_c_export_name(&func.name);
    let result_c_name = if clean_prefix.is_empty() {
        format!("{fn_c_base}_result")
    } else {
        format!("{clean_prefix}_{fn_c_base}_result")
    };

    Some(ExportedRet::Result {
        result_c_name,
        ok_ty,
        err_ty,
    })
}

fn collect_referenced_types(
    program: &MirProgram,
    ty: &Ty,
    structs: &mut BTreeSet<String>,
    enums: &mut BTreeSet<String>,
) {
    if let Ty::Named { name, args } = ty {
        if matches!(name.as_str(), "Ref" | "Ptr" | "MutRef" | "MutPtr") {
            if let Some(inner) = args.first() {
                collect_referenced_types(program, inner, structs, enums);
            }
            return;
        }
        if is_unit_enum_name(program, name) {
            enums.insert(name.clone());
            return;
        }
        if let Some(sdef) = program.structs.get(name) {
            if structs.insert(name.clone()) {
                for (_, fty) in &sdef.fields {
                    collect_referenced_types(program, fty, structs, enums);
                }
            }
        }
    }
}

fn topo_sort_structs(
    program: &MirProgram,
    names: &BTreeSet<String>,
) -> Result<Vec<String>, String> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum State {
        Visiting,
        Visited,
    }

    fn dfs(
        program: &MirProgram,
        name: &str,
        allowed: &BTreeSet<String>,
        state: &mut BTreeMap<String, State>,
        out: &mut Vec<String>,
    ) -> Result<(), String> {
        match state.get(name) {
            Some(State::Visited) => return Ok(()),
            Some(State::Visiting) => {
                return Err(format!(
                    "recursive by-value struct cycle in C ABI: `{name}`"
                ));
            }
            None => {}
        }
        state.insert(name.to_string(), State::Visiting);
        if let Some(sdef) = program.structs.get(name) {
            for (_, fty) in &sdef.fields {
                if let Ty::Named { name: dep, .. } = fty {
                    if allowed.contains(dep) {
                        dfs(program, dep, allowed, state, out)?;
                    }
                }
            }
        }
        state.insert(name.to_string(), State::Visited);
        out.push(name.to_string());
        Ok(())
    }

    let mut state = BTreeMap::new();
    let mut out = Vec::with_capacity(names.len());
    for name in names {
        dfs(program, name, names, &mut state, &mut out)?;
    }
    Ok(out)
}

fn public_c_type_str(
    ty: &Ty,
    struct_c_names: &BTreeMap<String, String>,
    enum_c_names: &BTreeMap<String, String>,
) -> Result<String, String> {
    match ty {
        Ty::Prim(p) => match p {
            PrimTy::Bool => Ok("bool".to_string()),
            PrimTy::Char => Ok("uint32_t".to_string()),
            PrimTy::I8 => Ok("int8_t".to_string()),
            PrimTy::I16 => Ok("int16_t".to_string()),
            PrimTy::I32 => Ok("int32_t".to_string()),
            PrimTy::I64 => Ok("int64_t".to_string()),
            PrimTy::Isize => Ok("intptr_t".to_string()),
            PrimTy::U8 => Ok("uint8_t".to_string()),
            PrimTy::U16 => Ok("uint16_t".to_string()),
            PrimTy::U32 => Ok("uint32_t".to_string()),
            PrimTy::U64 => Ok("uint64_t".to_string()),
            PrimTy::Usize => Ok("size_t".to_string()),
            PrimTy::F32 => Ok("float".to_string()),
            PrimTy::F64 => Ok("double".to_string()),
            _ => Err(format!("unsupported primitive in C ABI: {}", ty.display())),
        },
        Ty::IntVar => Ok("int64_t".to_string()),
        Ty::FloatVar => Ok("double".to_string()),
        Ty::Named { name, args } => match name.as_str() {
            "Ref" | "Ptr" => match args.first() {
                Some(inner) => {
                    let c = public_c_type_str(inner, struct_c_names, enum_c_names)?;
                    Ok(format!("{c} const *"))
                }
                None => Ok("void const *".to_string()),
            },
            "MutRef" | "MutPtr" => match args.first() {
                Some(inner) => {
                    let c = public_c_type_str(inner, struct_c_names, enum_c_names)?;
                    Ok(format!("{c} *"))
                }
                None => Ok("void *".to_string()),
            },
            _ => {
                if let Some(c) = enum_c_names.get(name) {
                    Ok(c.clone())
                } else if let Some(c) = struct_c_names.get(name) {
                    Ok(c.clone())
                } else {
                    Err(format!("unexported named type `{}` in C ABI", ty.display()))
                }
            }
        },
        _ => Err(format!("unsupported type in C ABI: {}", ty.display())),
    }
}

fn emit_public_unit_enum(out: &mut String, e: &ExportedEnum) {
    let _ = writeln!(out, "typedef enum {} {{", e.c_name);
    if e.variants.is_empty() {
        let _ = writeln!(out, "    {}_V__empty = 0", e.c_name);
    } else {
        for (idx, v_c) in e.variants.iter().enumerate() {
            let comma = if idx + 1 < e.variants.len() { "," } else { "" };
            let _ = writeln!(out, "    {v_c} = {idx}{comma}");
        }
    }
    let _ = writeln!(out, "}} {};\n", e.c_name);
}

fn emit_public_struct(
    out: &mut String,
    s: &ExportedStruct,
    struct_c_names: &BTreeMap<String, String>,
    enum_c_names: &BTreeMap<String, String>,
) -> Result<(), String> {
    let _ = writeln!(out, "typedef struct {} {{", s.c_name);
    if s.fields.is_empty() {
        out.push_str("    uint8_t _empty;\n");
    } else {
        for (fname, fty) in &s.fields {
            let c_field = mangle_field_name(fname);
            let c_fty = public_c_type_str(fty, struct_c_names, enum_c_names)?;
            let _ = writeln!(out, "    {c_fty} {c_field};");
        }
    }
    let _ = writeln!(out, "}} {};\n", s.c_name);
    Ok(())
}

fn emit_public_result_struct(
    out: &mut String,
    result_c_name: &str,
    ok_ty: Option<&Ty>,
    err_ty: Option<&Ty>,
    struct_c_names: &BTreeMap<String, String>,
    enum_c_names: &BTreeMap<String, String>,
) -> Result<(), String> {
    let _ = writeln!(out, "typedef struct {result_c_name} {{");
    out.push_str("    bool is_ok;\n");
    if let Some(ok) = ok_ty {
        let ok_c = public_c_type_str(ok, struct_c_names, enum_c_names)?;
        let _ = writeln!(out, "    {ok_c} ok;");
    }
    if let Some(err) = err_ty {
        let err_c = public_c_type_str(err, struct_c_names, enum_c_names)?;
        let _ = writeln!(out, "    {err_c} err;");
    }
    let _ = writeln!(out, "}} {result_c_name};\n");
    Ok(())
}

fn format_public_fn_sig(
    ef: &ExportedFn,
    struct_c_names: &BTreeMap<String, String>,
    enum_c_names: &BTreeMap<String, String>,
    use_wrapper_names: bool,
) -> Result<String, String> {
    let ret_c = match &ef.ret {
        ExportedRet::Void => "void".to_string(),
        ExportedRet::Value(ty) => public_c_type_str(ty, struct_c_names, enum_c_names)?,
        ExportedRet::Result { result_c_name, .. } => result_c_name.clone(),
    };
    if ef.params.is_empty() {
        return Ok(format!("{ret_c} {}(void)", ef.c_name));
    }
    let mut param_strs = Vec::with_capacity(ef.params.len());
    for p in &ef.params {
        let pname = if use_wrapper_names {
            &p.wrapper_c_name
        } else {
            &p.header_c_name
        };
        let p_c = public_c_type_str(&p.ty, struct_c_names, enum_c_names)?;
        if p.mode == ParamMode::Inout {
            param_strs.push(format!("{p_c} *{pname}"));
        } else {
            param_strs.push(format!("{p_c} {pname}"));
        }
    }
    Ok(format!("{ret_c} {}({})", ef.c_name, param_strs.join(", ")))
}

fn is_identical_c_layout(program: &MirProgram, ty: &Ty) -> bool {
    match ty {
        Ty::Prim(p) => is_c_abi_prim_value(*p),
        Ty::IntVar | Ty::FloatVar => true,
        Ty::Named { name, .. } => match name.as_str() {
            "Ref" | "Ptr" | "MutRef" | "MutPtr" => true,
            _ => program.structs.get(name).is_some_and(|s| s.is_repr_c),
        },
        _ => false,
    }
}

fn convert_to_internal_expr(
    program: &MirProgram,
    ty: &Ty,
    expr: &str,
    internal_types: &CTypeRegistry,
) -> Result<String, String> {
    if is_identical_c_layout(program, ty) {
        return Ok(expr.to_string());
    }
    if is_unit_enum_ty(program, ty) {
        let int_c = internal_types
            .c_type_of(ty)
            .ok_or_else(|| format!("unregistered internal enum type `{}`", ty.display()))?;
        return Ok(format!("({int_c})({expr})"));
    }
    if let Ty::Named { name, .. } = ty {
        if let Some(sdef) = program.structs.get(name) {
            if !sdef.is_repr_c {
                let pub_c = mangle_c_export_name(name);
                return Ok(format!("faro_abi_to_internal_{pub_c}({expr})"));
            }
        }
    }
    Err(format!(
        "cannot convert C ABI value of type `{}` to internal representation",
        ty.display()
    ))
}

fn convert_from_internal_expr(
    program: &MirProgram,
    ty: &Ty,
    expr: &str,
    struct_c_names: &BTreeMap<String, String>,
    enum_c_names: &BTreeMap<String, String>,
) -> Result<String, String> {
    if is_identical_c_layout(program, ty) {
        return Ok(expr.to_string());
    }
    if is_unit_enum_ty(program, ty) {
        let pub_c = public_c_type_str(ty, struct_c_names, enum_c_names)?;
        return Ok(format!("({pub_c})({expr})"));
    }
    if let Ty::Named { name, .. } = ty {
        if let Some(sdef) = program.structs.get(name) {
            if !sdef.is_repr_c {
                let pub_c = mangle_c_export_name(name);
                return Ok(format!("faro_abi_from_internal_{pub_c}({expr})"));
            }
        }
    }
    Err(format!(
        "cannot convert internal value of type `{}` to C ABI representation",
        ty.display()
    ))
}

fn emit_non_repr_c_converters(
    program: &MirProgram,
    s: &ExportedStruct,
    internal_types: &CTypeRegistry,
    struct_c_names: &BTreeMap<String, String>,
    enum_c_names: &BTreeMap<String, String>,
    out: &mut String,
) -> Result<(), String> {
    let s_ty = Ty::Named {
        name: s.faro_name.clone(),
        args: Vec::new(),
    };
    let int_c = internal_types
        .c_type_of(&s_ty)
        .ok_or_else(|| format!("unregistered internal struct `{}`", s.faro_name))?;
    let pub_c = &s.c_name;

    let _ = writeln!(
        out,
        "FARO_MAYBE_UNUSED static inline {int_c} faro_abi_to_internal_{pub_c}({pub_c} v) {{"
    );
    let _ = writeln!(out, "    {int_c} out = {{0}};");
    if s.fields.is_empty() {
        out.push_str("    (void)v;\n");
    } else {
        for (fname, fty) in &s.fields {
            let f_c = mangle_field_name(fname);
            let conv = convert_to_internal_expr(program, fty, &format!("v.{f_c}"), internal_types)?;
            let _ = writeln!(out, "    out.{f_c} = {conv};");
        }
    }
    out.push_str("    return out;\n}\n\n");

    let _ = writeln!(
        out,
        "FARO_MAYBE_UNUSED static inline {pub_c} faro_abi_from_internal_{pub_c}({int_c} v) {{"
    );
    let _ = writeln!(out, "    {pub_c} out = {{0}};");
    if s.fields.is_empty() {
        out.push_str("    (void)v;\n");
    } else {
        for (fname, fty) in &s.fields {
            let f_c = mangle_field_name(fname);
            let conv = convert_from_internal_expr(
                program,
                fty,
                &format!("v.{f_c}"),
                struct_c_names,
                enum_c_names,
            )?;
            let _ = writeln!(out, "    out.{f_c} = {conv};");
        }
    }
    out.push_str("    return out;\n}\n\n");
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn emit_c_abi_wrapper_fn(
    program: &MirProgram,
    ef: &ExportedFn,
    type_info: &ProgramTypeInfo,
    internal_types: &CTypeRegistry,
    fn_names: &BTreeMap<MirFnId, String>,
    struct_c_names: &BTreeMap<String, String>,
    enum_c_names: &BTreeMap<String, String>,
    out: &mut String,
) -> Result<(), String> {
    let func = program
        .get_fn(ef.fn_id)
        .ok_or_else(|| format!("missing exported fn {}", ef.fn_id))?;
    let internal_fn_c = fn_names
        .get(&ef.fn_id)
        .ok_or_else(|| format!("missing mangled C name for {}", ef.fn_id))?;

    let sig = format_public_fn_sig(ef, struct_c_names, enum_c_names, true)?;
    let _ = writeln!(out, "{sig} {{");

    for p in &ef.params {
        if p.mode == ParamMode::Inout {
            let msg_lit = c_string_literal(&format!(
                "null pointer passed for inout parameter {}",
                p.raw_name
            ));
            let _ = writeln!(
                out,
                "    if ({} == NULL) {{ faro_trap(\"null\", {msg_lit}, __FILE__, (uint32_t)__LINE__); }}",
                p.wrapper_c_name
            );
        }
    }

    if ef.uses_caps {
        out.push_str("    FaroCapCtx faro_caps = {0};\n");
    }

    let mut call_args = Vec::with_capacity(ef.params.len() + usize::from(ef.uses_caps));
    let mut inout_writebacks = Vec::new();

    for (idx, p) in ef.params.iter().enumerate() {
        let pname = &p.wrapper_c_name;
        if p.mode == ParamMode::Inout {
            if is_identical_c_layout(program, &p.ty) {
                call_args.push(pname.clone());
            } else {
                let int_c = internal_types
                    .c_type_of(&p.ty)
                    .ok_or_else(|| format!("unregistered internal type `{}`", p.ty.display()))?;
                let tmp = format!("faro_abi_tmp_{idx}");
                let conv_in =
                    convert_to_internal_expr(program, &p.ty, &format!("*{pname}"), internal_types)?;
                let _ = writeln!(out, "    {int_c} {tmp} = {conv_in};");
                let conv_out =
                    convert_from_internal_expr(program, &p.ty, &tmp, struct_c_names, enum_c_names)?;
                inout_writebacks.push(format!("    *{pname} = {conv_out};"));
                call_args.push(format!("&{tmp}"));
            }
        } else {
            let conv = convert_to_internal_expr(program, &p.ty, pname, internal_types)?;
            call_args.push(conv);
        }
    }

    if ef.uses_caps {
        call_args.push("&faro_caps".to_string());
    }

    let call_expr = format!("{internal_fn_c}({})", call_args.join(", "));
    let internal_ret_ty = type_info.fn_c_ret_ty(func);
    let internal_ret_c = internal_types.c_type_of(&internal_ret_ty).ok_or_else(|| {
        format!(
            "unregistered internal return type `{}`",
            internal_ret_ty.display()
        )
    })?;

    match &ef.ret {
        ExportedRet::Void => {
            let _ = writeln!(out, "    (void){call_expr};");
            for wb in inout_writebacks {
                let _ = writeln!(out, "{wb}");
            }
        }
        ExportedRet::Value(ty) => {
            let _ = writeln!(out, "    {internal_ret_c} faro_abi_raw = {call_expr};");
            for wb in inout_writebacks {
                let _ = writeln!(out, "{wb}");
            }
            let conv = convert_from_internal_expr(
                program,
                ty,
                "faro_abi_raw",
                struct_c_names,
                enum_c_names,
            )?;
            let _ = writeln!(out, "    return {conv};");
        }
        ExportedRet::Result {
            result_c_name,
            ok_ty,
            err_ty,
        } => {
            let _ = writeln!(out, "    {internal_ret_c} faro_abi_raw = {call_expr};");
            for wb in inout_writebacks {
                let _ = writeln!(out, "{wb}");
            }
            let _ = writeln!(out, "    {result_c_name} faro_abi_out = {{0}};");
            out.push_str("    faro_abi_out.is_ok = faro_abi_raw.is_ok;\n");
            match (ok_ty, err_ty) {
                (Some(ok), Some(err)) => {
                    let ok_conv = convert_from_internal_expr(
                        program,
                        ok,
                        "faro_abi_raw.u.ok",
                        struct_c_names,
                        enum_c_names,
                    )?;
                    let err_conv = convert_from_internal_expr(
                        program,
                        err,
                        "faro_abi_raw.u.err",
                        struct_c_names,
                        enum_c_names,
                    )?;
                    out.push_str("    if (faro_abi_raw.is_ok) {\n");
                    let _ = writeln!(out, "        faro_abi_out.ok = {ok_conv};");
                    out.push_str("    } else {\n");
                    let _ = writeln!(out, "        faro_abi_out.err = {err_conv};");
                    out.push_str("    }\n");
                }
                (Some(ok), None) => {
                    let ok_conv = convert_from_internal_expr(
                        program,
                        ok,
                        "faro_abi_raw.u.ok",
                        struct_c_names,
                        enum_c_names,
                    )?;
                    out.push_str("    if (faro_abi_raw.is_ok) {\n");
                    let _ = writeln!(out, "        faro_abi_out.ok = {ok_conv};");
                    out.push_str("    }\n");
                }
                (None, Some(err)) => {
                    let err_conv = convert_from_internal_expr(
                        program,
                        err,
                        "faro_abi_raw.u.err",
                        struct_c_names,
                        enum_c_names,
                    )?;
                    out.push_str("    if (!faro_abi_raw.is_ok) {\n");
                    let _ = writeln!(out, "        faro_abi_out.err = {err_conv};");
                    out.push_str("    }\n");
                }
                (None, None) => {}
            }
            out.push_str("    return faro_abi_out;\n");
        }
    }

    out.push_str("}\n\n");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use faro_check::{check_workspace_detailed, SourceFile};
    use faro_mir::lower_workspace;

    fn lower_src(src: &str) -> MirProgram {
        let checked = check_workspace_detailed(&[SourceFile {
            name: "abi_unit.faro".to_string(),
            content: src.to_string(),
        }]);
        assert!(
            checked.diagnostics.is_empty(),
            "diagnostics: {:?}",
            checked.diagnostics
        );
        lower_workspace(&checked).expect("lower_workspace")
    }

    #[test]
    fn filters_non_c_abi_fns_and_exports_repr_c_and_unit_enums() {
        let src = r#"
@repr(C)
pub struct Packet {
    pub seq: u32,
    pub flags: u8,
}

pub enum ErrCode {
    BadSeq,
    Empty,
}

pub struct PlainPoint {
    pub x: i64,
    pub y: i64,
}

pub fn make_packet(seq: u32, flags: u8) -> Packet {
    return Packet(seq: seq, flags: flags)
}

pub fn translate_point(inout p: PlainPoint, dx: i64) -> i64 ! ErrCode {
    if dx == 0 {
        fail ErrCode.BadSeq
    }
    p.x = p.x + dx
    return p.x + p.y
}

pub fn greet(name: String) -> usize {
    return name.len()
}

fn private_helper(x: i64) -> i64 {
    return x + 1
}

@test
fn unit_test_ignored() {
    assert(true)
}

pub fn main() {
}
"#;
        let prog = lower_src(src);
        let bundle = emit_c_abi_library(
            &prog,
            &CAbiOptions {
                header_guard: "MY_PKG_H".to_string(),
                lib_prefix: "mypkg".to_string(),
                contract_mode: ContractMode::PubOnly,
                ..Default::default()
            },
        )
        .expect("emit_c_abi_library");

        assert!(!bundle.header_h.contains("faro_rt.h"));
        assert!(!bundle.header_h.contains("FaroT_"));
        assert!(bundle.header_h.contains("#ifndef MY_PKG_H"));
        assert!(bundle.header_h.contains("#ifdef __cplusplus"));
        assert!(bundle.header_h.contains("typedef enum ErrCode {"));
        assert!(bundle.header_h.contains("ErrCode_BadSeq = 0"));
        assert!(bundle.header_h.contains("typedef struct Packet {"));
        assert!(bundle.header_h.contains("typedef struct PlainPoint {"));
        assert!(bundle.header_h.contains("void mypkg_init(void);"));
        assert!(bundle.header_h.contains("void mypkg_cleanup(void);"));
        assert!(bundle.header_h.contains("int64_t mypkg_live_allocs(void);"));

        assert_eq!(
            bundle.exported_fns,
            vec!["mypkg_make_packet", "mypkg_translate_point"]
        );
        assert!(bundle.exported_types.contains(&"Packet".to_string()));
        assert!(bundle.exported_types.contains(&"ErrCode".to_string()));
        assert!(bundle.exported_types.contains(&"PlainPoint".to_string()));
        assert!(bundle
            .exported_types
            .contains(&"mypkg_translate_point_result".to_string()));
        assert!(!bundle.source_c.contains("int main(void)"));
    }

    #[test]
    fn empty_prefix_uses_unprefixed_fn_names_and_caps_wrapper() {
        let src = r#"
pub cap Clock {
    fn now(self) -> u64
}
struct FixedClock {
    t: u64,
}
impl Clock for FixedClock {
    fn now(self) -> u64 {
        return self.t
    }
}
pub fn tick(t: u64) -> u64 {
    let clk = FixedClock(t: t)
    with { Clock: clk } {
        return Clock.now()
    }
}
"#;
        let prog = lower_src(src);
        let bundle = emit_c_abi_library(
            &prog,
            &CAbiOptions {
                header_guard: "UNPREFIXED_H".to_string(),
                lib_prefix: String::new(),
                contract_mode: ContractMode::All,
                ..Default::default()
            },
        )
        .expect("emit_c_abi_library");

        assert_eq!(bundle.exported_fns, vec!["tick"]);
        assert!(bundle.header_h.contains("uint64_t tick(uint64_t t);"));
        assert!(bundle.source_c.contains("FaroCapCtx faro_caps = {0};"));
        assert!(bundle.source_c.contains("void faro_init(void)"));
    }

    #[test]
    fn sanitize_header_guard_avoids_reserved_c11_identifiers() {
        assert_eq!(sanitize_header_guard("MY_PKG_H"), "MY_PKG_H");
        assert_eq!(sanitize_header_guard("_RESERVED_H"), "FARO_H_RESERVED_H");
        assert_eq!(sanitize_header_guard("__DOUBLE_H"), "FARO_H_DOUBLE_H");
        assert_eq!(sanitize_header_guard("FOO__BAR"), "FARO_H_FOO_BAR");
        assert_eq!(sanitize_header_guard("123_H"), "FARO_H_123_H");
        assert_eq!(sanitize_header_guard(""), "FARO_H_ABI_H");
        assert_eq!(sanitize_header_guard("my-pkg.h"), "FARO_H_MY_PKG_H");
    }

    #[test]
    fn rejects_reserved_runtime_type_lifecycle_and_enum_enumerator_collisions() {
        // 1. Non-@repr(C) struct colliding with faro_rt.h / FaroCapCtx / FaroT_*
        for bad_name in ["FaroStr", "FaroCapCtx", "FaroT_Custom"] {
            let src = format!(
                "pub struct {bad_name} {{ pub x: i64 }}\npub fn f(v: {bad_name}) -> i64 {{ return v.x }}"
            );
            let prog = lower_src(&src);
            let err = emit_c_abi_library(&prog, &CAbiOptions::default())
                .expect_err("expected reserved runtime type collision error");
            assert!(err.contains("collides"), "unexpected err: {err}");
        }

        // 2. Unit enum colliding with faro_rt.h type name
        let enum_rt_prog = lower_src("pub enum FaroVec { Empty }");
        let err = emit_c_abi_library(&enum_rt_prog, &CAbiOptions::default())
            .expect_err("expected unit enum reserved runtime type collision");
        assert!(err.contains("collides"), "unexpected err: {err}");

        // 3. Lifecycle function colliding with exported struct name (`faro_init`)
        let lc_prog = lower_src(
            "pub struct faro_init { pub x: i64 }\npub fn use_it(v: faro_init) -> i64 { return v.x }",
        );
        let err = emit_c_abi_library(&lc_prog, &CAbiOptions::default())
            .expect_err("expected lifecycle collision error");
        assert!(err.contains("lifecycle"), "unexpected err: {err}");

        // 4. Cross-enum enumerator collision (`Foo::Bar_Baz` vs `Foo_Bar::Baz`)
        let cross_enum_prog = lower_src("pub enum Foo { Bar_Baz }\npub enum Foo_Bar { Baz }");
        let err = emit_c_abi_library(&cross_enum_prog, &CAbiOptions::default())
            .expect_err("expected cross-enum enumerator collision");
        assert!(err.contains("enumerator"), "unexpected err: {err}");

        // 5. Enumerator colliding with exported function name (`Foo_Bar` vs fn `Foo_Bar`)
        let enum_fn_prog = lower_src("pub enum Foo { Bar }\npub fn Bar() -> i64 { return 1 }");
        let err = emit_c_abi_library(
            &enum_fn_prog,
            &CAbiOptions {
                header_guard: "COLLISION_H".to_string(),
                lib_prefix: "Foo".to_string(),
                contract_mode: ContractMode::PubOnly,
                ..Default::default()
            },
        )
        .expect_err("expected enum enumerator vs fn collision");
        assert!(err.contains("enumerator"), "unexpected err: {err}");
    }
}

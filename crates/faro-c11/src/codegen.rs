//! Core MIR -> ISO C11 code generator with Perceus RC emission.

use crate::caps::{
    analyze_caps_with_mode, analyze_fn_cap_stacks, cap_vtable_c_name, compute_dynamic_vtable_ops,
    emit_cap_type_decls, emit_cap_vtables_and_adapters, resolve_cap_impl_ty,
    resolve_impl_name_for_ty, CapAnalysis, CapDispatchMode, DynamicVtableOp, FnCapStackPlan,
};
use crate::mangle::{mangle_field_name, mangle_fn_name, mangle_ident};
use crate::rc::{
    analyze_program_rc_with_types_and_mode, infer_program_type_info, is_known_enum_name,
    is_result_ty, BlockRcPlan, FnRcPlan, ProgramTypeInfo, RcOp,
};
use crate::types::CTypeRegistry;
use faro_diag::Span;
use faro_mir::{
    BlockId, ContractKind, ContractMode, LocalId, MatchTestKind, MirCallee, MirConst,
    MirContractClause, MirFn, MirFnId, MirParam, MirProgram, MirStmt, Operand, Place, Projection,
    Rvalue, Terminator,
};
use faro_syntax::ast::{BinaryOp, ParamMode, UnaryOp};
use faro_types::ty::{PrimTy, Ty};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;

/// Options controlling what host entrypoints and runtime checks [`emit_c11`] generates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodegenOptions {
    /// Emit `int main(void)` invoking `program.entry_main` (ignored if `emit_tests` is `true`).
    pub emit_main: bool,
    /// Emit `int main(void)` running every `@test` function in `program.tests`.
    pub emit_tests: bool,
    /// Check `faro_rt_live_allocs() == 0` before returning from generated `main()`.
    pub check_leaks: bool,
    /// Runtime contract checking mode (`All`, `PubOnly`, or `None`).
    pub contract_mode: ContractMode,
    /// Optional substring filter applied to `@test` functions when `emit_tests` is `true`.
    pub test_filter: Option<String>,
    /// Emit zero-libc, zero-heap freestanding C11 targeting `faro_rt_freestanding.h`.
    pub freestanding: bool,
    /// MIR functions proven statically by Tier 3 SMT verification; their runtime contracts are elided.
    pub proven_fns: BTreeSet<MirFnId>,
}

impl Default for CodegenOptions {
    fn default() -> Self {
        Self {
            emit_main: true,
            emit_tests: false,
            check_leaks: true,
            contract_mode: ContractMode::All,
            test_filter: None,
            freestanding: false,
            proven_fns: BTreeSet::new(),
        }
    }
}

/// Returns `true` when `func` matches `filter`, using the same substring rule as `faro_mir::Interpreter::run_tests`.
pub fn test_matches_filter(func: &MirFn, filter: Option<&str>) -> bool {
    let Some(pat) = filter else {
        return true;
    };
    let qualified = format!("{}::{}", func.module_id, func.name);
    func.name.contains(pat) || qualified.contains(pat)
}

/// Generated ISO C11 translation unit and deterministic MIR-to-C function name table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodegenOutput {
    pub c_source: String,
    pub fn_names: BTreeMap<MirFnId, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum NarrowFact {
    EnumVariant(String),
    ResultSide(bool), // true = Ok, false = Err
}

/// Emits a self-contained ISO C11 translation unit for `program`.
pub fn emit_c11(program: &MirProgram, opts: &CodegenOptions) -> Result<CodegenOutput, String> {
    if opts.freestanding && (opts.emit_main || opts.emit_tests) {
        return Err(
            "freestanding mode does not support hosted `emit_main` or `emit_tests`".to_string(),
        );
    }
    let orig_contract_eval_fns = collect_contract_eval_fns(program);
    let type_info = infer_program_type_info(program);
    let stripped = strip_proven_contracts(program, &opts.proven_fns);
    let program = stripped.as_ref();
    let mut types = CTypeRegistry::from_program_with_mode(program, opts.freestanding)?;
    let cap_analysis = analyze_caps_with_mode(program, opts.contract_mode);
    let emit_cap_ctx = !cap_analysis.caps.is_empty();
    let dynamic_ops = compute_dynamic_vtable_ops(program, &cap_analysis, &type_info);
    ensure_program_types_registered(program, &type_info, &dynamic_ops, &mut types);

    let static_const_inits = collect_static_const_inits(program, &types, opts.freestanding)?;
    let const_inits = collect_const_inits(program, &types, opts.freestanding)?;

    let emitted_fns = collect_emitted_fns(
        program,
        opts.contract_mode,
        opts.freestanding,
        &orig_contract_eval_fns,
        &static_const_inits,
        &const_inits,
    );
    let old_ctx_plan = compute_old_ctx_plan(program, &emitted_fns, opts.contract_mode);
    let closure_wrappers =
        collect_closure_wrappers(program, &emitted_fns, &old_ctx_plan, &type_info, &mut types);
    let rc_plans =
        analyze_program_rc_with_types_and_mode(program, &types, &type_info, opts.contract_mode);

    let mut fn_names = BTreeMap::new();
    for func in &program.fns {
        let name = if fn_has_external_c_abi(func) && !func.is_closure && func.owner.is_none() {
            func.name.clone()
        } else {
            mangle_fn_name(program, func.id)
        };
        fn_names.insert(func.id, name);
    }

    let mut helpers = HelperEmitter::new(&types, opts.freestanding);
    let mut fn_bodies = String::new();

    for func in &program.fns {
        if !emitted_fns.contains(&func.id) {
            continue;
        }
        let rc_plan = rc_plans.get(&func.id);
        emit_fn_def(
            program,
            func,
            opts.contract_mode,
            opts.freestanding,
            &old_ctx_plan,
            &cap_analysis,
            &dynamic_ops,
            &type_info,
            &types,
            rc_plan,
            &closure_wrappers,
            &fn_names,
            &mut helpers,
            &mut fn_bodies,
        )?;
    }
    if let Some(panic_id) = program.panic_handler {
        if let Some(panic_fn) = program.get_fn(panic_id) {
            let panic_c_name = fn_names
                .get(&panic_id)
                .ok_or_else(|| format!("missing name for panic handler {panic_id}"))?;
            if panic_c_name != "faro_user_panic_handler" {
                let p_c = panic_fn
                    .params
                    .first()
                    .map(|p| c_ty_str(&types, &p.ty))
                    .transpose()?
                    .unwrap_or_else(|| "FaroPanicInfo".to_string());
                let _ = writeln!(
                    fn_bodies,
                    "_Noreturn void faro_user_panic_handler({p_c} info) {{\n    {panic_c_name}(info);\n}}\n"
                );
            }
        }
    }

    let mut closure_decls = String::new();
    emit_closure_wrappers(
        program,
        &cap_analysis,
        &type_info,
        &closure_wrappers,
        &types,
        &fn_names,
        opts.freestanding,
        &mut helpers,
        &mut closure_decls,
    )?;

    let mut cap_vtables_decls = String::new();
    if emit_cap_ctx {
        emit_cap_vtables_and_adapters(
            program,
            &cap_analysis,
            &dynamic_ops,
            &type_info,
            &types,
            &fn_names,
            &mut helpers,
            &mut cap_vtables_decls,
        )?;
    }

    let mut out = String::with_capacity(4096 + fn_bodies.len() + closure_decls.len());
    if opts.freestanding {
        if program.panic_handler.is_some() {
            out.push_str("#define FARO_HAS_PANIC_HANDLER 1\n");
        }
        out.push_str("#include \"faro_rt_freestanding.h\"\n\n");
    } else {
        out.push_str("#include \"faro_rt.h\"\n");
        out.push_str("#include <inttypes.h>\n");
        out.push_str("#include <math.h>\n");
        out.push_str("#include <stdio.h>\n");
        out.push_str("#include <string.h>\n\n");
    }
    out.push_str(
        "#ifndef FARO_MAYBE_UNUSED\n\
         #if defined(__GNUC__) || defined(__clang__)\n\
         #define FARO_MAYBE_UNUSED __attribute__((unused))\n\
         #else\n\
         #define FARO_MAYBE_UNUSED\n\
         #endif\n\
         #endif\n\n",
    );

    out.push_str(&types.emit_decls());
    emit_comptime_static_asserts(program, &types, &mut out)?;
    emit_extern_fn_decls(program, &types, &mut out)?;

    if !helpers.decls.is_empty() {
        out.push_str("/* Generated C11 runtime/equality/shift helpers */\n\n");
        out.push_str(&helpers.decls);
    }

    if emit_cap_ctx {
        emit_cap_type_decls(program, &cap_analysis, &dynamic_ops, &types, &mut out)?;
    }
    emit_globals_decls(
        program,
        &types,
        &fn_names,
        opts.freestanding,
        &static_const_inits,
        &const_inits,
        &mut out,
    )?;
    emit_old_ctx_typedefs(program, &old_ctx_plan, &types, &mut out)?;
    emit_fn_forward_decls(
        program,
        &emitted_fns,
        &old_ctx_plan,
        &cap_analysis,
        &type_info,
        &types,
        &fn_names,
        opts.freestanding,
        &const_inits,
        &mut out,
    )?;
    out.push_str(&cap_vtables_decls);
    out.push_str(&closure_decls);
    out.push_str(&fn_bodies);

    if opts.emit_tests {
        emit_test_main(
            program,
            &cap_analysis,
            &type_info,
            &types,
            &fn_names,
            opts,
            &mut out,
        )?;
    } else if opts.emit_main {
        emit_entry_main(
            program,
            &cap_analysis,
            &type_info,
            &types,
            &fn_names,
            opts.check_leaks,
            &mut out,
        )?;
    }

    Ok(CodegenOutput {
        c_source: out,
        fn_names,
    })
}

pub(crate) fn ret_ty_for_fn_ty(ret: &faro_types::ty::RetTy) -> Ty {
    if ret.errors.is_empty() {
        ret.ty.clone()
    } else {
        let err_ty = if ret.errors.len() == 1 {
            Ty::Named {
                name: ret.errors.iter().next().unwrap().clone(),
                args: Vec::new(),
            }
        } else {
            Ty::ErrorUnion(ret.errors.clone())
        };
        Ty::Named {
            name: "Result".into(),
            args: vec![ret.ty.clone(), err_ty],
        }
    }
}

fn register_nested_fn_ret_tys(ty: &Ty, types: &mut CTypeRegistry) {
    match ty {
        Ty::Fn { params, ret, .. } => {
            let _ = types.c_type(&ret_ty_for_fn_ty(ret));
            for (_, p) in params {
                register_nested_fn_ret_tys(p, types);
            }
            register_nested_fn_ret_tys(&ret.ty, types);
        }
        Ty::Tuple(elems) => {
            for e in elems {
                register_nested_fn_ret_tys(e, types);
            }
        }
        Ty::Array(elem, _) | Ty::Range(elem) => register_nested_fn_ret_tys(elem, types),
        Ty::Named { args, .. } => {
            for a in args {
                register_nested_fn_ret_tys(a, types);
            }
        }
        _ => {}
    }
}

fn ensure_program_types_registered(
    program: &MirProgram,
    type_info: &ProgramTypeInfo,
    dynamic_ops: &BTreeMap<String, Vec<DynamicVtableOp>>,
    types: &mut CTypeRegistry,
) {
    let _ = types.c_type(&Ty::Prim(PrimTy::Unit));
    let _ = types.c_type(&Ty::Prim(PrimTy::Bool));
    let _ = types.c_type(&Ty::Prim(PrimTy::Usize));
    for &fn_id in program.consts.values() {
        if let Some(f) = program.get_fn(fn_id) {
            let _ = types.c_type(&type_info.fn_c_ret_ty(f));
        }
    }
    for func in &program.fns {
        let _ = types.c_type(&type_info.fn_c_ret_ty(func));
        register_nested_fn_ret_tys(&func.ret_ty, types);
        for p in &func.params {
            let _ = types.c_type(&p.ty);
            register_nested_fn_ret_tys(&p.ty, types);
        }
        for l in &func.locals {
            let eff_ty = type_info.effective_local_ty(func, l.id);
            let _ = types.c_type(eff_ty);
            register_nested_fn_ret_tys(eff_ty, types);
            if let Some(err_ty) = type_info.call_dual_err_tys.get(&(func.id, l.id)) {
                let _ = types.c_type(err_ty);
            }
        }
    }
    for st in &program.statics {
        let _ = types.c_type(&st.ty);
        register_nested_fn_ret_tys(&st.ty, types);
    }
    for ext in &program.extern_fns {
        let _ = types.c_type(&ext.ret_ty);
        register_nested_fn_ret_tys(&ext.ret_ty, types);
        for (_, _, pty) in &ext.params {
            let _ = types.c_type(pty);
            register_nested_fn_ret_tys(pty, types);
        }
    }
    for ca in &program.comptime_asserts {
        let nty = Ty::Named {
            name: ca.type_name.clone(),
            args: Vec::new(),
        };
        if program.structs.contains_key(&ca.type_name) || program.enums.contains_key(&ca.type_name)
        {
            let _ = types.c_type(&nty);
        }
    }
    for sdef in program.structs.values() {
        for (_, fty) in &sdef.fields {
            register_nested_fn_ret_tys(fty, types);
        }
    }
    for payloads in program.enum_payloads.values() {
        for ptys in payloads.values() {
            for pty in ptys {
                register_nested_fn_ret_tys(pty, types);
            }
        }
    }
    for err_ty in type_info.fn_err_tys.values() {
        let _ = types.c_type(err_ty);
    }
    for ((_, impl_type), ops) in &program.cap_impls {
        let impl_ty = resolve_cap_impl_ty(program, impl_type, ops);
        let _ = types.c_type(&impl_ty);
    }
    for vops in dynamic_ops.values() {
        for vop in vops {
            let _ = types.c_type(&vop.ret_ty);
            register_nested_fn_ret_tys(&vop.ret_ty, types);
            if let Ty::Named { name, args } = &vop.ret_ty {
                if name == "Result" && args.len() >= 2 {
                    let _ = types.c_type(&args[1]);
                }
            }
            for (_, pty) in &vop.params {
                let _ = types.c_type(pty);
                register_nested_fn_ret_tys(pty, types);
            }
        }
    }
    for func in &program.fns {
        for bb in &func.blocks {
            if let Terminator::Call {
                callee: MirCallee::Builtin { target, method },
                args,
                dst,
                ..
            } = &bb.terminator
            {
                if target == "Vec" && method == "try_push" {
                    let alloc_err = Ty::Named {
                        name: "AllocErr".into(),
                        args: Vec::new(),
                    };
                    let _ = types.c_type(&alloc_err);
                    let _ = types.c_type(&Ty::Named {
                        name: "Result".into(),
                        args: vec![Ty::Prim(PrimTy::Unit), alloc_err],
                    });
                } else if target == "Shared" && method == "try_new" {
                    let alloc_err = Ty::Named {
                        name: "AllocErr".into(),
                        args: Vec::new(),
                    };
                    let _ = types.c_type(&alloc_err);
                    let dst_ty = resolve_place_ty_static(program, func, type_info, dst);
                    let inner_opt = match dst_ty {
                        Some(Ty::Named { name, args }) if name == "Shared" => {
                            args.into_iter().next()
                        }
                        Some(Ty::Named { name, args }) if name == "Result" => {
                            match args.into_iter().next() {
                                Some(Ty::Named { name, args }) if name == "Shared" => {
                                    args.into_iter().next()
                                }
                                _ => None,
                            }
                        }
                        _ => None,
                    }
                    .or_else(|| {
                        args.first().and_then(|a| match &a.operand {
                            Operand::Copy(p) | Operand::Move(p) => {
                                resolve_place_ty_static(program, func, type_info, p)
                            }
                            Operand::Const(MirConst::Int(_, t) | MirConst::Float(_, t)) => {
                                Some(normalize_ty(t))
                            }
                            Operand::Const(MirConst::Bool(_)) => Some(Ty::Prim(PrimTy::Bool)),
                            Operand::Const(MirConst::Char(_)) => Some(Ty::Prim(PrimTy::Char)),
                            Operand::Const(MirConst::Str(_)) => Some(Ty::Prim(PrimTy::String)),
                            Operand::Const(MirConst::Unit) => Some(Ty::Prim(PrimTy::Unit)),
                            Operand::Const(MirConst::FnRef(_)) => None,
                        })
                    });
                    if let Some(inner) = inner_opt {
                        let sh = Ty::Named {
                            name: "Shared".into(),
                            args: vec![inner],
                        };
                        let _ = types.c_type(&sh);
                        let _ = types.c_type(&Ty::Named {
                            name: "Result".into(),
                            args: vec![sh, alloc_err],
                        });
                    }
                } else if matches!(
                    method.as_str(),
                    "checked_add" | "checked_sub" | "checked_mul"
                ) {
                    if let Some(prim) = match target.as_str() {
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
                        _ => None,
                    } {
                        let _ = types.c_type(&Ty::Named {
                            name: "Option".into(),
                            args: vec![Ty::Prim(prim)],
                        });
                    }
                } else if matches!(target.as_str(), "task" | "TaskScope") {
                    let _ = types.c_type(&Ty::Fn {
                        params: Vec::new(),
                        ret: Box::new(faro_types::ty::RetTy::pure(Ty::Prim(PrimTy::Unit))),
                        uses: Vec::new(),
                    });
                }
            } else if let Terminator::Call {
                callee: MirCallee::CapOp { cap_name, op_name },
                ..
            } = &bb.terminator
            {
                let io_err = Ty::Named {
                    name: "IoErr".into(),
                    args: Vec::new(),
                };
                match (cap_name.as_str(), op_name.as_str()) {
                    ("Fs", "read_to_string") => {
                        let _ = types.c_type(&io_err);
                        let _ = types.c_type(&Ty::Named {
                            name: "Result".into(),
                            args: vec![Ty::Prim(PrimTy::String), io_err],
                        });
                    }
                    ("Fs", "write") => {
                        let _ = types.c_type(&io_err);
                        let _ = types.c_type(&Ty::Named {
                            name: "Result".into(),
                            args: vec![Ty::Prim(PrimTy::Unit), io_err],
                        });
                    }
                    ("Env", "args") => {
                        let _ = types.c_type(&Ty::Named {
                            name: "Vec".into(),
                            args: vec![Ty::Prim(PrimTy::String)],
                        });
                    }
                    ("Env", "var") => {
                        let _ = types.c_type(&Ty::Named {
                            name: "Option".into(),
                            args: vec![Ty::Prim(PrimTy::String)],
                        });
                    }
                    ("Process", "exec") => {
                        let proc_out = Ty::Named {
                            name: "ProcessOutput".into(),
                            args: Vec::new(),
                        };
                        let _ = types.c_type(&io_err);
                        let _ = types.c_type(&proc_out);
                        let _ = types.c_type(&Ty::Named {
                            name: "Result".into(),
                            args: vec![proc_out, io_err],
                        });
                    }
                    _ => {}
                }
            }
        }
    }
}

pub(crate) fn c_ty_str(types: &CTypeRegistry, ty: &Ty) -> Result<String, String> {
    types
        .c_type_of(ty)
        .ok_or_else(|| format!("unregistered type in C11 codegen: {}", ty.display()))
}

fn zero_init_for_ty(
    program: &MirProgram,
    types: &CTypeRegistry,
    ty: &Ty,
) -> Result<String, String> {
    match ty {
        Ty::Prim(p) => match p {
            PrimTy::Bool => Ok("false".to_string()),
            PrimTy::Char
            | PrimTy::I8
            | PrimTy::I16
            | PrimTy::I32
            | PrimTy::I64
            | PrimTy::Isize
            | PrimTy::U8
            | PrimTy::U16
            | PrimTy::U32
            | PrimTy::U64
            | PrimTy::Usize => Ok("0".to_string()),
            PrimTy::F32 => Ok("0.0f".to_string()),
            PrimTy::F64 => Ok("0.0".to_string()),
            PrimTy::Unit | PrimTy::Never | PrimTy::String | PrimTy::Str | PrimTy::StaticStr => {
                Ok("{0}".to_string())
            }
        },
        Ty::IntVar => Ok("0".to_string()),
        Ty::FloatVar => Ok("0.0".to_string()),
        Ty::TypeParam(_) => Ok("NULL".to_string()),
        Ty::Named { name, args } if matches!(name.as_str(), "Atomic" | "Volatile") => args
            .first()
            .map(|inner| zero_init_for_ty(program, types, inner))
            .unwrap_or_else(|| Ok("0".to_string())),
        Ty::Named { name, .. }
            if matches!(
                name.as_str(),
                "Ref" | "MutRef" | "Ptr" | "MutPtr" | "Mmio" | "TaskScope"
            ) =>
        {
            Ok("NULL".to_string())
        }
        Ty::Named { name, .. } if is_unit_enum(program, name) => {
            let c_ty = c_ty_str(types, ty)?;
            Ok(format!("({c_ty})0"))
        }
        _ => Ok("{0}".to_string()),
    }
}

fn is_unit_enum(program: &MirProgram, name: &str) -> bool {
    if matches!(name, "AllocErr" | "Ordering" | "IoErr") {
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

fn builtin_struct_fields(name: &str) -> Option<Vec<(String, Ty)>> {
    match name {
        "PanicInfo" => Some(vec![
            ("message".to_string(), Ty::Prim(PrimTy::Str)),
            ("file".to_string(), Ty::Prim(PrimTy::Str)),
            ("line".to_string(), Ty::Prim(PrimTy::U32)),
        ]),
        "ProcessOutput" => Some(vec![
            ("code".to_string(), Ty::Prim(PrimTy::I32)),
            ("stdout".to_string(), Ty::Prim(PrimTy::String)),
            ("stderr".to_string(), Ty::Prim(PrimTy::String)),
        ]),
        _ => None,
    }
}

fn builtin_struct_field_ty(name: &str, field: &str) -> Option<Ty> {
    builtin_struct_fields(name)?
        .into_iter()
        .find(|(f, _)| f == field)
        .map(|(_, ty)| ty)
}

fn const_global_c_name(name: &str) -> String {
    format!("faro_const_{}", mangle_ident(name))
}

fn static_global_c_name(name: &str) -> String {
    format!("faro_static_{}", mangle_ident(name))
}

fn const_inited_c_name(name: &str) -> String {
    format!("faro_const_inited_{}", mangle_ident(name))
}

fn const_getter_c_name(name: &str) -> String {
    format!("faro_get_const_{}", mangle_ident(name))
}

#[derive(Debug, Clone)]
enum ConstInitVal {
    Unit,
    Bool(bool),
    Char(char),
    Int(i128, Ty),
    Float(f64, Ty),
    Str(String),
    ZeroInitArray(usize),
    Array(Vec<ConstInitVal>),
    Tuple(Vec<ConstInitVal>),
    Struct(String, Vec<(String, ConstInitVal)>),
    Enum(String, String, Vec<ConstInitVal>),
    Option(Option<Box<ConstInitVal>>),
    Atomic(Box<ConstInitVal>),
}

fn const_init_is_zero(val: &ConstInitVal) -> bool {
    match val {
        ConstInitVal::Unit => true,
        ConstInitVal::Bool(b) => !*b,
        ConstInitVal::Char(c) => *c == '\0',
        ConstInitVal::Int(v, _) => *v == 0,
        ConstInitVal::Float(v, _) => *v == 0.0 && !v.is_sign_negative(),
        ConstInitVal::ZeroInitArray(_) => true,
        _ => false,
    }
}

fn eval_const_init_op(op: &Operand, env: &BTreeMap<LocalId, ConstInitVal>) -> Option<ConstInitVal> {
    match op {
        Operand::Copy(p) | Operand::Move(p) if p.projections.is_empty() => {
            env.get(&p.local).cloned()
        }
        Operand::Copy(_) | Operand::Move(_) => None,
        Operand::Const(c) => match c {
            MirConst::Unit => Some(ConstInitVal::Unit),
            MirConst::Bool(b) => Some(ConstInitVal::Bool(*b)),
            MirConst::Char(ch) => Some(ConstInitVal::Char(*ch)),
            MirConst::Int(v, ty) => Some(ConstInitVal::Int(*v, ty.clone())),
            MirConst::Float(v, ty) => Some(ConstInitVal::Float(*v, ty.clone())),
            MirConst::Str(s) => Some(ConstInitVal::Str(s.clone())),
            MirConst::FnRef(_) => None,
        },
    }
}

fn format_const_init_c_expr(
    program: &MirProgram,
    types: &CTypeRegistry,
    val: &ConstInitVal,
    ty: &Ty,
) -> Option<String> {
    let ty = normalize_ty(ty);
    match val {
        ConstInitVal::Unit => Some("{ 0 }".to_string()),
        ConstInitVal::Bool(b) => Some(if *b { "true" } else { "false" }.to_string()),
        ConstInitVal::Char(ch) => Some(format!("UINT32_C({})", *ch as u32)),
        ConstInitVal::Int(v, int_ty) => format_int_const(*v, int_ty).ok(),
        ConstInitVal::Float(v, flt_ty) => {
            if !v.is_finite() {
                return None;
            }
            format_float_const(*v, flt_ty).ok()
        }
        ConstInitVal::Str(s) => {
            let lit = c_string_literal(s);
            Some(format!("{{ {lit}, {}u, false }}", s.len()))
        }
        ConstInitVal::ZeroInitArray(len) => {
            if *len == 0 {
                Some("{ 0 }".to_string())
            } else {
                Some("{ { 0 } }".to_string())
            }
        }
        ConstInitVal::Array(elems) => {
            let Ty::Array(elem_ty, len) = &ty else {
                return None;
            };
            if *len == 0 || elems.is_empty() {
                return Some("{ 0 }".to_string());
            }
            let mut parts = Vec::with_capacity(elems.len());
            for el in elems {
                parts.push(format_const_init_c_expr(program, types, el, elem_ty)?);
            }
            Some(format!("{{ {{ {} }} }}", parts.join(", ")))
        }
        ConstInitVal::Tuple(elems) => {
            if elems.is_empty() {
                return Some("{ 0 }".to_string());
            }
            let Ty::Tuple(elem_tys) = &ty else {
                return None;
            };
            let mut parts = Vec::with_capacity(elems.len());
            for (i, (el, ety)) in elems.iter().zip(elem_tys.iter()).enumerate() {
                let expr = format_const_init_c_expr(program, types, el, ety)?;
                parts.push(format!(".f{i} = {expr}"));
            }
            Some(format!("{{ {} }}", parts.join(", ")))
        }
        ConstInitVal::Struct(type_name, fields) => {
            if fields.is_empty() {
                return Some("{ 0 }".to_string());
            }
            let sdef = program.structs.get(type_name)?;
            let mut parts = Vec::with_capacity(fields.len());
            for (fname, fval) in fields {
                let fty = sdef
                    .fields
                    .iter()
                    .find(|(n, _)| n == fname)
                    .map(|(_, t)| t)?;
                let cf = mangle_field_name(fname);
                let expr = format_const_init_c_expr(program, types, fval, fty)?;
                parts.push(format!(".{cf} = {expr}"));
            }
            Some(format!("{{ {} }}", parts.join(", ")))
        }
        ConstInitVal::Enum(enum_name, variant, fields) => {
            let ety = Ty::Named {
                name: enum_name.clone(),
                args: Vec::new(),
            };
            let c_ty = types.c_type_of(&ety)?;
            let is_tagged = program
                .enum_payloads
                .get(enum_name)
                .is_some_and(|m| m.values().any(|ts| !ts.is_empty()));
            if !is_tagged {
                let v_ident = mangle_ident(variant);
                Some(format!("{c_ty}_V_{v_ident}"))
            } else {
                let v_tag = mangle_ident(variant);
                if fields.is_empty() {
                    Some(format!("{{ .tag = {c_ty}_TAG_{v_tag} }}"))
                } else {
                    let ptys = program.enum_payloads.get(enum_name)?.get(variant)?;
                    let v_field = mangle_field_name(variant);
                    let mut parts = Vec::with_capacity(fields.len());
                    for (i, (fv, ft)) in fields.iter().zip(ptys.iter()).enumerate() {
                        let expr = format_const_init_c_expr(program, types, fv, ft)?;
                        parts.push(format!(".f{i} = {expr}"));
                    }
                    Some(format!(
                        "{{ .tag = {c_ty}_TAG_{v_tag}, .u = {{ .{v_field} = {{ {} }} }} }}",
                        parts.join(", ")
                    ))
                }
            }
        }
        ConstInitVal::Option(inner_opt) => match inner_opt {
            None => Some("{ .is_some = false }".to_string()),
            Some(inner_val) => {
                let Ty::Named { name, args } = &ty else {
                    return None;
                };
                if name != "Option" {
                    return None;
                }
                let inner_ty = args.first()?;
                let inner_expr = format_const_init_c_expr(program, types, inner_val, inner_ty)?;
                Some(format!("{{ .is_some = true, .value = {inner_expr} }}"))
            }
        },
        ConstInitVal::Atomic(inner_val) => {
            let inner_ty = match &ty {
                Ty::Named { name, args } if name == "Atomic" => {
                    args.first().cloned().unwrap_or(Ty::Prim(PrimTy::U64))
                }
                _ => ty.clone(),
            };
            format_const_init_c_expr(program, types, inner_val, &inner_ty)
        }
    }
}

fn try_const_init_c_expr(
    program: &MirProgram,
    types: &CTypeRegistry,
    target_ty: &Ty,
    init_fn_id: MirFnId,
) -> Option<String> {
    let func = program.get_fn(init_fn_id)?;
    if !func.params.is_empty() || func.is_fallible {
        return None;
    }
    let mut env: BTreeMap<LocalId, ConstInitVal> = BTreeMap::new();
    let mut bb_id = BlockId(0);
    let mut steps = 0usize;
    while steps < 256 {
        steps += 1;
        let bb = func.blocks.get(bb_id.0)?;
        for stmt in &bb.stmts {
            match stmt {
                MirStmt::Assign(dst, rv) if dst.projections.is_empty() => {
                    let val = match rv {
                        Rvalue::Use(op) => eval_const_init_op(op, &env)?,
                        Rvalue::ArrayRepeat { elem, count: _ } => {
                            let ev = eval_const_init_op(elem, &env)?;
                            if !const_init_is_zero(&ev) {
                                return None;
                            }
                            let len = match normalize_ty(&func.locals[dst.local.0].ty) {
                                Ty::Array(_, n) => n,
                                _ => match normalize_ty(target_ty) {
                                    Ty::Array(_, n) => n,
                                    _ => return None,
                                },
                            };
                            ConstInitVal::ZeroInitArray(len)
                        }
                        Rvalue::Array(ops) => {
                            let mut elems = Vec::with_capacity(ops.len());
                            for op in ops {
                                elems.push(eval_const_init_op(op, &env)?);
                            }
                            ConstInitVal::Array(elems)
                        }
                        Rvalue::Tuple(ops) => {
                            let mut elems = Vec::with_capacity(ops.len());
                            for op in ops {
                                elems.push(eval_const_init_op(op, &env)?);
                            }
                            ConstInitVal::Tuple(elems)
                        }
                        Rvalue::Struct { type_name, fields } => {
                            let mut vals = Vec::with_capacity(fields.len());
                            for (fname, op) in fields {
                                vals.push((fname.clone(), eval_const_init_op(op, &env)?));
                            }
                            ConstInitVal::Struct(type_name.clone(), vals)
                        }
                        Rvalue::Enum {
                            enum_name,
                            variant,
                            fields,
                        } => {
                            let mut vals = Vec::with_capacity(fields.len());
                            for op in fields {
                                vals.push(eval_const_init_op(op, &env)?);
                            }
                            ConstInitVal::Enum(enum_name.clone(), variant.clone(), vals)
                        }
                        Rvalue::WrapOption(opt_op) => match opt_op {
                            None => ConstInitVal::Option(None),
                            Some(op) => {
                                ConstInitVal::Option(Some(Box::new(eval_const_init_op(op, &env)?)))
                            }
                        },
                        _ => return None,
                    };
                    env.insert(dst.local, val);
                }
                MirStmt::Nop => {}
                _ => return None,
            }
        }
        match &bb.terminator {
            Terminator::Goto(next) => bb_id = *next,
            Terminator::Call {
                callee: MirCallee::Builtin { target, method },
                args,
                dst,
                next_bb,
                unwind_fail_bb: None,
                ..
            } if target == "Atomic" && method == "new" && dst.projections.is_empty() => {
                let val = eval_const_init_op(&args.first()?.operand, &env)?;
                env.insert(dst.local, ConstInitVal::Atomic(Box::new(val)));
                bb_id = *next_bb;
            }
            Terminator::Return(op) => {
                let val = eval_const_init_op(op, &env)?;
                return format_const_init_c_expr(program, types, &val, target_ty);
            }
            _ => return None,
        }
    }
    None
}

fn collect_static_const_inits(
    program: &MirProgram,
    types: &CTypeRegistry,
    freestanding: bool,
) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    for st in &program.statics {
        if let Some(expr) = try_const_init_c_expr(program, types, &st.ty, st.init_fn) {
            out.insert(st.name.clone(), expr);
        } else if freestanding {
            return Err(format!(
                "static `{}` requires a compile-time constant initializer in freestanding mode",
                st.name
            ));
        }
    }
    Ok(out)
}

fn collect_const_inits(
    program: &MirProgram,
    types: &CTypeRegistry,
    freestanding: bool,
) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    for (name, &init_fn_id) in &program.consts {
        let init_fn = program
            .get_fn(init_fn_id)
            .ok_or_else(|| format!("missing const init function {init_fn_id} for `{name}`"))?;
        if let Some(expr) = try_const_init_c_expr(program, types, &init_fn.ret_ty, init_fn_id) {
            out.insert(name.clone(), expr);
        } else if freestanding {
            return Err(format!(
                "const `{name}` requires a compile-time constant initializer in freestanding mode"
            ));
        }
    }
    Ok(out)
}

fn emit_comptime_static_asserts(
    program: &MirProgram,
    types: &CTypeRegistry,
    out: &mut String,
) -> Result<(), String> {
    if program.comptime_asserts.is_empty() {
        return Ok(());
    }
    out.push_str("/* Compile-time size_of / align_of assertions */\n");
    for ca in &program.comptime_asserts {
        let op = if ca.is_align { "_Alignof" } else { "sizeof" };
        let msg = if ca.is_align {
            "comptime align_of assertion failed"
        } else {
            "comptime size_of assertion failed"
        };
        let c_ty = crate::builtins::resolve_size_align_c_type(types, &ca.type_name)?
            .unwrap_or_else(|| "uint8_t".to_string());
        let _ = writeln!(
            out,
            "_Static_assert({op}({c_ty}) == {}, \"{msg}\");",
            ca.expected
        );
    }
    out.push('\n');
    Ok(())
}

fn emit_extern_fn_decls(
    program: &MirProgram,
    types: &CTypeRegistry,
    out: &mut String,
) -> Result<(), String> {
    if program.extern_fns.is_empty() {
        return Ok(());
    }
    out.push_str("/* External C FFI declarations */\n");
    for ext in &program.extern_fns {
        let (noreturn_prefix, ret_c) = match &ext.ret_ty {
            Ty::Prim(PrimTy::Never) => ("_Noreturn ", "void".to_string()),
            Ty::Prim(PrimTy::Unit) => ("", "void".to_string()),
            other => ("", c_ty_str(types, other)?),
        };
        let params_c = if ext.params.is_empty() {
            "void".to_string()
        } else {
            let mut parts = Vec::with_capacity(ext.params.len());
            for (pname, pmode, pty) in &ext.params {
                let p_c = c_ty_str(types, pty)?;
                let safe_p = mangle_ident(pname);
                if *pmode == ParamMode::Inout {
                    parts.push(format!("{p_c} *{safe_p}"));
                } else {
                    parts.push(format!("{p_c} {safe_p}"));
                }
            }
            parts.join(", ")
        };
        let _ = writeln!(
            out,
            "extern {noreturn_prefix}{ret_c} {}({params_c});",
            ext.name
        );
    }
    out.push('\n');
    Ok(())
}

fn emit_globals_decls(
    program: &MirProgram,
    types: &CTypeRegistry,
    fn_names: &BTreeMap<MirFnId, String>,
    freestanding: bool,
    static_const_inits: &BTreeMap<String, String>,
    const_inits: &BTreeMap<String, String>,
    out: &mut String,
) -> Result<(), String> {
    if !program.consts.is_empty() || !program.statics.is_empty() {
        out.push_str("/* Global const and static storage */\n");
    }

    for (name, &init_fn_id) in &program.consts {
        let init_fn = program
            .get_fn(init_fn_id)
            .ok_or_else(|| format!("missing const init function {init_fn_id} for `{name}`"))?;
        let c_ty = c_ty_str(types, &init_fn.ret_ty)?;
        let gname = const_global_c_name(name);
        if freestanding {
            if let Some(init_expr) = const_inits.get(name) {
                let _ = writeln!(
                    out,
                    "FARO_MAYBE_UNUSED static const {c_ty} {gname} = {init_expr};"
                );
                continue;
            }
        }
        let inited = const_inited_c_name(name);
        let _ = writeln!(out, "FARO_MAYBE_UNUSED static {c_ty} {gname};");
        let _ = writeln!(out, "FARO_MAYBE_UNUSED static bool {inited} = false;");
    }

    for st in &program.statics {
        let c_ty = c_ty_str(types, &st.ty)?;
        let gname = static_global_c_name(&st.name);
        if freestanding {
            if let Some(init_expr) = static_const_inits.get(&st.name) {
                let _ = writeln!(
                    out,
                    "FARO_MAYBE_UNUSED static {c_ty} {gname} = {init_expr};"
                );
                continue;
            }
        }
        let _ = writeln!(out, "FARO_MAYBE_UNUSED static {c_ty} {gname};");
    }

    if !program.consts.is_empty() || !program.statics.is_empty() {
        out.push('\n');
    }

    let _ = fn_names;
    Ok(())
}

fn should_check_requires(func: &MirFn, mode: ContractMode) -> bool {
    match mode {
        ContractMode::All => true,
        ContractMode::PubOnly => func.is_pub,
        ContractMode::None => false,
    }
}

fn should_check_invariant(
    program: &MirProgram,
    type_name: &str,
    is_ctor: bool,
    mode: ContractMode,
) -> bool {
    match mode {
        ContractMode::All => true,
        ContractMode::PubOnly => {
            is_ctor && program.structs.get(type_name).is_some_and(|s| s.is_pub)
        }
        ContractMode::None => false,
    }
}

struct OldCtxPlan {
    owners: BTreeSet<MirFnId>,
    slots: BTreeMap<MirFnId, BTreeMap<String, (usize, Ty)>>,
    fn_old_owner: BTreeMap<MirFnId, MirFnId>,
}

fn fn_has_read_old(func: &MirFn) -> bool {
    func.blocks.iter().any(|bb| {
        bb.stmts
            .iter()
            .any(|s| matches!(s, MirStmt::Assign(_, Rvalue::ReadOld(_))))
    })
}

fn compute_old_ctx_plan(
    program: &MirProgram,
    emitted_fns: &BTreeSet<MirFnId>,
    contract_mode: ContractMode,
) -> OldCtxPlan {
    let mut plan = OldCtxPlan {
        owners: BTreeSet::new(),
        slots: BTreeMap::new(),
        fn_old_owner: BTreeMap::new(),
    };
    if contract_mode != ContractMode::All {
        return plan;
    }

    let mut candidate_closures: BTreeMap<MirFnId, MirFnId> = BTreeMap::new();
    let mut worklist: Vec<(MirFnId, MirFnId)> = Vec::new();

    for func in &program.fns {
        if !emitted_fns.contains(&func.id) || func.old_captures.is_empty() {
            continue;
        }
        plan.owners.insert(func.id);
        let mut slot_map = BTreeMap::new();
        for (idx, cap) in func.old_captures.iter().enumerate() {
            let slot_ty = program
                .get_fn(cap.eval_fn)
                .map(|f| f.ret_ty.clone())
                .unwrap_or(Ty::Prim(PrimTy::Unit));
            slot_map.insert(cap.slot_name.clone(), (idx, slot_ty));
        }
        plan.slots.insert(func.id, slot_map);
        for clause in func.ensures.iter().chain(&func.onfails) {
            plan.fn_old_owner.insert(clause.eval_fn, func.id);
            worklist.push((clause.eval_fn, func.id));
        }
    }

    while let Some((fid, owner_id)) = worklist.pop() {
        let Some(func) = program.get_fn(fid) else {
            continue;
        };
        for bb in &func.blocks {
            for stmt in &bb.stmts {
                if let MirStmt::Assign(_, Rvalue::Closure { fn_id: cl_id, .. }) = stmt {
                    if !candidate_closures.contains_key(cl_id) {
                        candidate_closures.insert(*cl_id, owner_id);
                        worklist.push((*cl_id, owner_id));
                    }
                }
            }
        }
    }

    let mut closure_needs_old: BTreeSet<MirFnId> = candidate_closures
        .keys()
        .copied()
        .filter(|cl_id| program.get_fn(*cl_id).is_some_and(fn_has_read_old))
        .collect();
    loop {
        let mut changed = false;
        for &cl_id in candidate_closures.keys() {
            if closure_needs_old.contains(&cl_id) {
                continue;
            }
            let Some(func) = program.get_fn(cl_id) else {
                continue;
            };
            let creates_needy = func.blocks.iter().any(|bb| {
                bb.stmts.iter().any(|stmt| {
                    matches!(
                        stmt,
                        MirStmt::Assign(_, Rvalue::Closure { fn_id: child, .. })
                        if closure_needs_old.contains(child)
                    )
                })
            });
            if creates_needy {
                closure_needs_old.insert(cl_id);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    for cl_id in closure_needs_old {
        if let Some(&owner_id) = candidate_closures.get(&cl_id) {
            plan.fn_old_owner.insert(cl_id, owner_id);
        }
    }

    plan
}

fn emit_old_ctx_typedefs(
    program: &MirProgram,
    old_ctx_plan: &OldCtxPlan,
    types: &CTypeRegistry,
    out: &mut String,
) -> Result<(), String> {
    if old_ctx_plan.owners.is_empty() {
        return Ok(());
    }
    out.push_str("/* Contract old(...) snapshot contexts */\n");
    for &owner_id in &old_ctx_plan.owners {
        let Some(func) = program.get_fn(owner_id) else {
            continue;
        };
        let _ = writeln!(out, "typedef struct FaroOld_{} {{", owner_id.0);
        for (idx, cap) in func.old_captures.iter().enumerate() {
            let cap_fn = program
                .get_fn(cap.eval_fn)
                .ok_or_else(|| format!("missing old capture fn {}", cap.eval_fn))?;
            let c_ty = c_ty_str(types, &cap_fn.ret_ty)?;
            let _ = writeln!(out, "    {c_ty} s_{idx};");
        }
        let _ = writeln!(out, "}} FaroOld_{};\n", owner_id.0);
    }
    Ok(())
}

fn collect_contract_eval_fns(program: &MirProgram) -> BTreeSet<MirFnId> {
    let mut contract_eval_fns = BTreeSet::new();
    for func in &program.fns {
        for c in func
            .requires
            .iter()
            .chain(&func.ensures)
            .chain(&func.onfails)
        {
            contract_eval_fns.insert(c.eval_fn);
        }
        for cap in &func.old_captures {
            contract_eval_fns.insert(cap.eval_fn);
        }
    }
    for sdef in program.structs.values() {
        for c in &sdef.invariants {
            contract_eval_fns.insert(c.eval_fn);
        }
    }
    contract_eval_fns
}

fn collect_place_read_locals(place: &Place, out: &mut BTreeSet<LocalId>) {
    for proj in &place.projections {
        if let Projection::Index(idx_op) = proj {
            collect_operand_locals(idx_op, out);
        }
    }
}

fn collect_operand_locals(op: &Operand, out: &mut BTreeSet<LocalId>) {
    if let Operand::Copy(p) | Operand::Move(p) = op {
        out.insert(p.local);
        collect_place_read_locals(p, out);
    }
}

fn collect_rvalue_locals(rv: &Rvalue, out: &mut BTreeSet<LocalId>) {
    match rv {
        Rvalue::Use(op)
        | Rvalue::Unary(_, op)
        | Rvalue::Len(op)
        | Rvalue::Discriminant(op)
        | Rvalue::ExtractField { base: op, .. }
        | Rvalue::MatchTest { scrutinee: op, .. }
        | Rvalue::WrapResult { value: op, .. } => collect_operand_locals(op, out),
        Rvalue::WrapOption(Some(op)) => collect_operand_locals(op, out),
        Rvalue::WrapOption(None)
        | Rvalue::ReadStatic(_)
        | Rvalue::ReadConst(_)
        | Rvalue::ReadOld(_) => {}
        Rvalue::Binary(_, a, b) | Rvalue::ArrayRepeat { elem: a, count: b } => {
            collect_operand_locals(a, out);
            collect_operand_locals(b, out);
        }
        Rvalue::Tuple(ops) | Rvalue::Array(ops) | Rvalue::Enum { fields: ops, .. } => {
            for op in ops {
                collect_operand_locals(op, out);
            }
        }
        Rvalue::Struct { fields, .. } => {
            for (_, op) in fields {
                collect_operand_locals(op, out);
            }
        }
        Rvalue::PlaceRef { place, .. } => {
            out.insert(place.local);
            collect_place_read_locals(place, out);
        }
        Rvalue::Closure { captures, .. } => {
            for (_, op) in captures {
                collect_operand_locals(op, out);
            }
        }
    }
}

fn collect_fn_read_locals(func: &MirFn) -> BTreeSet<LocalId> {
    let mut reads = BTreeSet::new();
    for bb in &func.blocks {
        for stmt in &bb.stmts {
            match stmt {
                MirStmt::Assign(dst, rv) => {
                    if dst.projections.is_empty() {
                        collect_rvalue_locals(rv, &mut reads);
                    } else {
                        reads.insert(dst.local);
                        collect_place_read_locals(dst, &mut reads);
                        collect_rvalue_locals(rv, &mut reads);
                    }
                }
                MirStmt::WriteStatic { value, .. } | MirStmt::InvariantCheck { value, .. } => {
                    collect_operand_locals(value, &mut reads);
                }
                MirStmt::PushCap {
                    value, inout_place, ..
                } => {
                    collect_operand_locals(value, &mut reads);
                    if let Some(p) = inout_place {
                        reads.insert(p.local);
                        collect_place_read_locals(p, &mut reads);
                    }
                }
                MirStmt::ContractCheck { cond, .. } => collect_operand_locals(cond, &mut reads),
                MirStmt::DiscardUnique { local, .. } => {
                    reads.insert(*local);
                }
                MirStmt::PopCap | MirStmt::Nop => {}
            }
        }
        match &bb.terminator {
            Terminator::Return(op) | Terminator::Fail(op) | Terminator::Branch { cond: op, .. } => {
                collect_operand_locals(op, &mut reads);
            }
            Terminator::Call {
                callee, args, dst, ..
            } => {
                if let MirCallee::Indirect(op) = callee {
                    collect_operand_locals(op, &mut reads);
                }
                for arg in args {
                    collect_operand_locals(&arg.operand, &mut reads);
                    if let Some(p) = &arg.inout_place {
                        reads.insert(p.local);
                        collect_place_read_locals(p, &mut reads);
                    }
                }
                if !dst.projections.is_empty() {
                    reads.insert(dst.local);
                    collect_place_read_locals(dst, &mut reads);
                }
            }
            Terminator::Goto(_) | Terminator::Trap { .. } | Terminator::Unreachable => {}
        }
    }
    reads
}

fn elide_proven_fn_contracts(func: &mut MirFn) {
    func.requires.clear();
    func.ensures.clear();
    func.onfails.clear();
    func.old_captures.clear();

    let param_locals: BTreeSet<LocalId> = func.params.iter().map(|p| p.local).collect();
    let mut candidate_locals = BTreeSet::new();
    for bb in &mut func.blocks {
        bb.stmts.retain(|stmt| {
            if let MirStmt::ContractCheck { cond, .. } = stmt {
                collect_operand_locals(cond, &mut candidate_locals);
                false
            } else {
                true
            }
        });
    }

    loop {
        let reads = collect_fn_read_locals(func);
        let mut changed = false;
        let mut new_candidates = BTreeSet::new();

        for bb in &mut func.blocks {
            if let Terminator::Call {
                callee: MirCallee::Builtin { target, method },
                args,
                dst,
                next_bb,
                unwind_fail_bb: None,
                ..
            } = &bb.terminator
            {
                if (target.is_empty() || target == "Range")
                    && (method == "forall" || method == "exists")
                    && dst.projections.is_empty()
                    && candidate_locals.contains(&dst.local)
                    && !reads.contains(&dst.local)
                    && !param_locals.contains(&dst.local)
                {
                    for arg in args {
                        collect_operand_locals(&arg.operand, &mut new_candidates);
                    }
                    bb.terminator = Terminator::Goto(*next_bb);
                    changed = true;
                }
            }

            bb.stmts.retain(|stmt| {
                if let MirStmt::Assign(dst, rv) = stmt {
                    if dst.projections.is_empty()
                        && candidate_locals.contains(&dst.local)
                        && !reads.contains(&dst.local)
                        && !param_locals.contains(&dst.local)
                    {
                        collect_rvalue_locals(rv, &mut new_candidates);
                        changed = true;
                        return false;
                    }
                }
                true
            });
        }

        if !changed {
            break;
        }
        candidate_locals.extend(new_candidates);
    }
}

pub(crate) fn strip_proven_contracts<'a>(
    program: &'a MirProgram,
    proven_fns: &BTreeSet<MirFnId>,
) -> std::borrow::Cow<'a, MirProgram> {
    if proven_fns.is_empty() {
        return std::borrow::Cow::Borrowed(program);
    }
    let mut stripped = program.clone();
    for func in &mut stripped.fns {
        if proven_fns.contains(&func.id) {
            elide_proven_fn_contracts(func);
        }
    }
    std::borrow::Cow::Owned(stripped)
}

fn collect_emitted_fns(
    program: &MirProgram,
    contract_mode: ContractMode,
    freestanding: bool,
    contract_eval_fns: &BTreeSet<MirFnId>,
    static_const_inits: &BTreeMap<String, String>,
    const_inits: &BTreeMap<String, String>,
) -> BTreeSet<MirFnId> {
    let mut emitted = BTreeSet::new();
    let mut worklist = Vec::new();
    let mut enqueue = |id: MirFnId| {
        if emitted.insert(id) {
            worklist.push(id);
        }
    };

    let skipped_inits: BTreeSet<MirFnId> = if freestanding {
        let mut s = BTreeSet::new();
        for st in &program.statics {
            if static_const_inits.contains_key(&st.name) {
                s.insert(st.init_fn);
            }
        }
        for (name, &cid) in &program.consts {
            if const_inits.contains_key(name) {
                s.insert(cid);
            }
        }
        s
    } else {
        BTreeSet::new()
    };

    for func in &program.fns {
        if !func.is_closure
            && !contract_eval_fns.contains(&func.id)
            && !skipped_inits.contains(&func.id)
        {
            enqueue(func.id);
        }
    }
    if let Some(main_id) = program.entry_main {
        enqueue(main_id);
    }
    for &tid in &program.tests {
        enqueue(tid);
    }
    for (name, &cid) in &program.consts {
        if !(freestanding && const_inits.contains_key(name)) {
            enqueue(cid);
        }
    }
    for st in &program.statics {
        if !(freestanding && static_const_inits.contains_key(&st.name)) {
            enqueue(st.init_fn);
        }
    }
    for sdef in program.structs.values() {
        if let Some(did) = sdef.discard_fn {
            enqueue(did);
        }
    }
    for ops in program.cap_impls.values() {
        for &fid in ops.values() {
            enqueue(fid);
        }
    }

    let visit_op = |op: &Operand, push: &mut dyn FnMut(MirFnId)| {
        if let Operand::Const(MirConst::FnRef(cid)) = op {
            push(*cid);
        }
    };

    while let Some(fid) = worklist.pop() {
        let Some(func) = program.get_fn(fid) else {
            continue;
        };
        let mut push = |cid: MirFnId| {
            if emitted.insert(cid) {
                worklist.push(cid);
            }
        };
        if should_check_requires(func, contract_mode) {
            for c in &func.requires {
                push(c.eval_fn);
            }
        }
        if contract_mode == ContractMode::All {
            for cap in &func.old_captures {
                push(cap.eval_fn);
            }
            for c in &func.ensures {
                push(c.eval_fn);
            }
            for c in &func.onfails {
                push(c.eval_fn);
            }
        }
        for bb in &func.blocks {
            for stmt in &bb.stmts {
                match stmt {
                    MirStmt::Assign(_, rv) => match rv {
                        Rvalue::Closure { fn_id, captures } => {
                            push(*fn_id);
                            for (_, op) in captures {
                                visit_op(op, &mut push);
                            }
                        }
                        Rvalue::Use(op)
                        | Rvalue::Unary(_, op)
                        | Rvalue::Len(op)
                        | Rvalue::Discriminant(op)
                        | Rvalue::ExtractField { base: op, .. }
                        | Rvalue::MatchTest { scrutinee: op, .. }
                        | Rvalue::WrapResult { value: op, .. } => visit_op(op, &mut push),
                        Rvalue::WrapOption(Some(op)) => visit_op(op, &mut push),
                        Rvalue::WrapOption(None)
                        | Rvalue::PlaceRef { .. }
                        | Rvalue::ReadStatic(_)
                        | Rvalue::ReadConst(_)
                        | Rvalue::ReadOld(_) => {}
                        Rvalue::Binary(_, a, b) | Rvalue::ArrayRepeat { elem: a, count: b } => {
                            visit_op(a, &mut push);
                            visit_op(b, &mut push);
                        }
                        Rvalue::Tuple(ops) | Rvalue::Array(ops) => {
                            for op in ops {
                                visit_op(op, &mut push);
                            }
                        }
                        Rvalue::Struct { fields, .. } => {
                            for (_, op) in fields {
                                visit_op(op, &mut push);
                            }
                        }
                        Rvalue::Enum { fields, .. } => {
                            for op in fields {
                                visit_op(op, &mut push);
                            }
                        }
                    },
                    MirStmt::WriteStatic { value, .. } => visit_op(value, &mut push),
                    MirStmt::InvariantCheck {
                        type_name, is_ctor, ..
                    } => {
                        if should_check_invariant(program, type_name, *is_ctor, contract_mode) {
                            if let Some(sdef) = program.structs.get(type_name) {
                                for inv in &sdef.invariants {
                                    push(inv.eval_fn);
                                }
                            }
                        }
                    }
                    MirStmt::DiscardUnique { .. }
                    | MirStmt::PushCap { .. }
                    | MirStmt::PopCap
                    | MirStmt::ContractCheck { .. }
                    | MirStmt::Nop => {}
                }
            }
            match &bb.terminator {
                Terminator::Return(op)
                | Terminator::Fail(op)
                | Terminator::Branch { cond: op, .. } => {
                    visit_op(op, &mut push);
                }
                Terminator::Call { callee, args, .. } => {
                    match callee {
                        MirCallee::Fn(cid) => push(*cid),
                        MirCallee::Indirect(op) => visit_op(op, &mut push),
                        MirCallee::Builtin { .. } | MirCallee::CapOp { .. } => {}
                    }
                    for arg in args {
                        visit_op(&arg.operand, &mut push);
                    }
                }
                Terminator::Goto(_) | Terminator::Trap { .. } | Terminator::Unreachable => {}
            }
        }
    }

    emitted
}

fn fn_has_external_c_abi(func: &MirFn) -> bool {
    func.export_abi.is_some() || func.is_interrupt || func.is_panic_handler
}

fn fn_returns_c_void(func: &MirFn) -> bool {
    !func.is_fallible
        && (matches!(func.ret_ty, Ty::Prim(PrimTy::Never))
            || (fn_has_external_c_abi(func) && matches!(func.ret_ty, Ty::Prim(PrimTy::Unit))))
}

fn format_fn_attr_prefix(func: &MirFn) -> String {
    let mut prefix = String::new();
    if let Some(sec) = &func.section {
        let sec_lit = c_string_literal(sec);
        let _ = writeln!(
            prefix,
            "#if !defined(__APPLE__)\n__attribute__((section({sec_lit})))\n#endif"
        );
    }
    if fn_has_external_c_abi(func) && !func.is_closure && func.owner.is_none() {
        if func.is_interrupt {
            prefix.push_str("__attribute__((used)) ");
        }
    } else {
        prefix.push_str("FARO_MAYBE_UNUSED static ");
    }
    if !func.is_fallible && matches!(func.ret_ty, Ty::Prim(PrimTy::Never)) {
        prefix.push_str("_Noreturn ");
    }
    prefix
}

#[allow(clippy::too_many_arguments)]
fn emit_fn_forward_decls(
    program: &MirProgram,
    emitted_fns: &BTreeSet<MirFnId>,
    old_ctx_plan: &OldCtxPlan,
    cap_analysis: &CapAnalysis,
    type_info: &ProgramTypeInfo,
    types: &CTypeRegistry,
    fn_names: &BTreeMap<MirFnId, String>,
    freestanding: bool,
    const_inits: &BTreeMap<String, String>,
    out: &mut String,
) -> Result<(), String> {
    let emit_cap_ctx = !cap_analysis.caps.is_empty();
    out.push_str("/* Function forward declarations */\n");
    for func in &program.fns {
        if !emitted_fns.contains(&func.id) {
            continue;
        }
        let takes_caps = emit_cap_ctx
            && cap_analysis.cap_using_fns.contains(&func.id)
            && !fn_has_external_c_abi(func);
        let sig = format_fn_signature(
            func,
            old_ctx_plan.fn_old_owner.get(&func.id).copied(),
            takes_caps,
            type_info,
            types,
            fn_names,
        )?;
        let prefix = format_fn_attr_prefix(func);
        let _ = writeln!(out, "{prefix}{sig};");
    }
    if let Some(panic_id) = program.panic_handler {
        if let Some(panic_fn) = program.get_fn(panic_id) {
            let panic_c_name = fn_names
                .get(&panic_id)
                .ok_or_else(|| format!("missing name for panic handler {panic_id}"))?;
            if panic_c_name != "faro_user_panic_handler" {
                let p_c = panic_fn
                    .params
                    .first()
                    .map(|p| c_ty_str(types, &p.ty))
                    .transpose()?
                    .unwrap_or_else(|| "FaroPanicInfo".to_string());
                let _ = writeln!(out, "_Noreturn void faro_user_panic_handler({p_c} info);");
            }
        }
    }
    out.push('\n');

    // Lazy init-once const getters (or direct const getters in freestanding mode)
    for (name, &init_fn_id) in &program.consts {
        let init_fn = program
            .get_fn(init_fn_id)
            .ok_or_else(|| format!("missing const init function {init_fn_id} for `{name}`"))?;
        let c_ty = c_ty_str(types, &init_fn.ret_ty)?;
        let gname = const_global_c_name(name);
        let getter = const_getter_c_name(name);
        if freestanding && const_inits.contains_key(name) {
            let _ = writeln!(
                out,
                "FARO_MAYBE_UNUSED static inline {c_ty} {getter}(void) {{\n\
                 \x20   return {gname};\n\
                 }}\n"
            );
            continue;
        }
        let c_fn = fn_names
            .get(&init_fn_id)
            .ok_or_else(|| format!("missing mangled name for {init_fn_id}"))?;
        let inited = const_inited_c_name(name);
        if emit_cap_ctx
            && cap_analysis.cap_using_fns.contains(&init_fn_id)
            && !fn_has_external_c_abi(init_fn)
        {
            let _ = writeln!(
                out,
                "FARO_MAYBE_UNUSED static {c_ty} {getter}(void) {{\n\
                 \x20   if (!{inited}) {{\n\
                 \x20       FaroCapCtx faro_caps = {{0}};\n\
                 \x20       {gname} = {c_fn}(&faro_caps);\n\
                 \x20       {inited} = true;\n\
                 \x20   }}\n\
                 \x20   return {gname};\n\
                 }}\n"
            );
        } else {
            let _ = writeln!(
                out,
                "FARO_MAYBE_UNUSED static {c_ty} {getter}(void) {{\n\
                 \x20   if (!{inited}) {{\n\
                 \x20       {gname} = {c_fn}();\n\
                 \x20       {inited} = true;\n\
                 \x20   }}\n\
                 \x20   return {gname};\n\
                 }}\n"
            );
        }
    }

    if !freestanding {
        // faro_init_globals
        out.push_str("FARO_MAYBE_UNUSED static void faro_init_globals(void) {\n");
        let any_static_uses_caps = emit_cap_ctx
            && program.statics.iter().any(|st| {
                cap_analysis.cap_using_fns.contains(&st.init_fn)
                    && program
                        .get_fn(st.init_fn)
                        .is_some_and(|f| !fn_has_external_c_abi(f))
            });
        if any_static_uses_caps {
            out.push_str("    FaroCapCtx faro_caps = {0};\n");
        }
        for name in program.consts.keys() {
            let getter = const_getter_c_name(name);
            let _ = writeln!(out, "    (void){getter}();");
        }
        for st in &program.statics {
            let c_fn = fn_names
                .get(&st.init_fn)
                .ok_or_else(|| format!("missing mangled name for {}", st.init_fn))?;
            let gname = static_global_c_name(&st.name);
            let cap_arg = if emit_cap_ctx
                && cap_analysis.cap_using_fns.contains(&st.init_fn)
                && program
                    .get_fn(st.init_fn)
                    .is_some_and(|f| !fn_has_external_c_abi(f))
            {
                "&faro_caps"
            } else {
                ""
            };
            let _ = writeln!(out, "    {gname} = {c_fn}({cap_arg});");
        }
        out.push_str("}\n\n");

        // faro_drop_globals: drop statics in reverse order, then initialized consts in reverse order.
        out.push_str("FARO_MAYBE_UNUSED static void faro_drop_globals(void) {\n");
        for st in program.statics.iter().rev() {
            if let Some(drop_fn) = types.drop_fn_name(&st.ty) {
                let gname = static_global_c_name(&st.name);
                let zero = zero_init_for_ty(program, types, &st.ty)?;
                let c_ty = c_ty_str(types, &st.ty)?;
                let _ = writeln!(out, "    {drop_fn}({gname});");
                let _ = writeln!(out, "    {gname} = ({c_ty}){zero};");
            }
        }
        for (name, &init_fn_id) in program.consts.iter().rev() {
            let init_fn = program
                .get_fn(init_fn_id)
                .ok_or_else(|| format!("missing const init function {init_fn_id} for `{name}`"))?;
            let inited = const_inited_c_name(name);
            if let Some(drop_fn) = types.drop_fn_name(&init_fn.ret_ty) {
                let gname = const_global_c_name(name);
                let zero = zero_init_for_ty(program, types, &init_fn.ret_ty)?;
                let c_ty = c_ty_str(types, &init_fn.ret_ty)?;
                let _ = writeln!(
                    out,
                    "    if ({inited}) {{\n\
                     \x20       {drop_fn}({gname});\n\
                     \x20       {gname} = ({c_ty}){zero};\n\
                     \x20       {inited} = false;\n\
                     \x20   }}"
                );
            } else {
                let _ = writeln!(out, "    {inited} = false;");
            }
        }
        out.push_str("}\n\n");
    }

    Ok(())
}

fn format_fn_signature(
    func: &MirFn,
    old_owner: Option<MirFnId>,
    uses_caps: bool,
    type_info: &ProgramTypeInfo,
    types: &CTypeRegistry,
    fn_names: &BTreeMap<MirFnId, String>,
) -> Result<String, String> {
    let c_name = fn_names
        .get(&func.id)
        .ok_or_else(|| format!("missing function name for {}", func.id))?;
    let ret_c = if fn_returns_c_void(func) {
        "void".to_string()
    } else {
        let ret_ty = type_info.fn_c_ret_ty(func);
        c_ty_str(types, &ret_ty)?
    };
    if func.params.is_empty() && old_owner.is_none() && !uses_caps {
        return Ok(format!("{ret_c} {c_name}(void)"));
    }
    let mut params = Vec::with_capacity(
        func.params.len() + usize::from(old_owner.is_some()) + usize::from(uses_caps),
    );
    for p in &func.params {
        let p_c = c_ty_str(types, &p.ty)?;
        let pname = format!("p_{}", p.local.0);
        if p.mode == ParamMode::Inout {
            params.push(format!("{p_c} *{pname}"));
        } else {
            params.push(format!("{p_c} {pname}"));
        }
    }
    if let Some(owner_id) = old_owner {
        params.push(format!("const FaroOld_{} *faro_old_ctx", owner_id.0));
    }
    if uses_caps {
        params.push("FaroCapCtx *faro_caps".to_string());
    }
    Ok(format!("{ret_c} {c_name}({})", params.join(", ")))
}

pub(crate) struct ClosureWrapperInfo {
    pub(crate) cap_count: usize,
    old_owner: Option<MirFnId>,
}

struct CoercedTrampoline {
    fn_id: MirFnId,
    expected_ret_ty: Ty,
    tramp_name: String,
}

pub(crate) struct ClosureWrapperPlan {
    pub(crate) wrappers: BTreeMap<MirFnId, ClosureWrapperInfo>,
    coerced: BTreeMap<(MirFnId, String), CoercedTrampoline>,
    next_coerce_idx: usize,
}

fn resolve_place_ty_static(
    program: &MirProgram,
    func: &MirFn,
    type_info: &ProgramTypeInfo,
    place: &Place,
) -> Option<Ty> {
    let mut ty = func
        .locals
        .get(place.local.0)
        .map(|l| type_info.effective_local_ty(func, l.id).clone())?;
    for proj in &place.projections {
        ty = match proj {
            Projection::Field(fname) => match &ty {
                Ty::Named { name, args } if name == "Mmio" => {
                    let inner = args.first()?;
                    if let Ty::Named { name: sname, .. } = inner {
                        let sdef = program.structs.get(sname)?;
                        sdef.fields
                            .iter()
                            .find(|(f, _)| f == fname)
                            .map(|(_, fty)| fty.clone())?
                    } else {
                        return None;
                    }
                }
                Ty::Named { name, .. } => {
                    if let Some(sdef) = program.structs.get(name) {
                        sdef.fields
                            .iter()
                            .find(|(f, _)| f == fname)
                            .map(|(_, fty)| fty.clone())?
                    } else {
                        builtin_struct_field_ty(name, fname)?
                    }
                }
                _ => return None,
            },
            Projection::TupleIndex(idx) => match &ty {
                Ty::Tuple(elems) => elems.get(*idx)?.clone(),
                _ => return None,
            },
            Projection::Index(_) => match &ty {
                Ty::Array(elem, _) => (**elem).clone(),
                Ty::Named { name, args }
                    if matches!(name.as_str(), "Vec" | "Slice" | "MutSlice" | "StaticSlice") =>
                {
                    args.first()?.clone()
                }
                Ty::Named { name, .. } if matches!(name.as_str(), "Bytes" | "String" | "str") => {
                    Ty::Prim(PrimTy::U8)
                }
                Ty::Prim(PrimTy::String | PrimTy::Str | PrimTy::StaticStr) | Ty::StrLit => {
                    Ty::Prim(PrimTy::U8)
                }
                _ => return None,
            },
            Projection::Deref => match &ty {
                Ty::Named { name, args }
                    if matches!(
                        name.as_str(),
                        "Ref" | "MutRef" | "Ptr" | "MutPtr" | "Shared"
                    ) =>
                {
                    args.first()?.clone()
                }
                _ => return None,
            },
        };
    }
    Some(ty)
}

fn maybe_record_coerced_trampoline(
    program: &MirProgram,
    type_info: &ProgramTypeInfo,
    types: &mut CTypeRegistry,
    plan: &mut ClosureWrapperPlan,
    fn_id: MirFnId,
    expected_ty: Option<&Ty>,
) {
    let Some(Ty::Fn { ret, .. }) = expected_ty.map(normalize_ty) else {
        return;
    };
    let Some(target_fn) = program.get_fn(fn_id) else {
        return;
    };
    let expected_ret_ty = ret_ty_for_fn_ty(&ret);
    let expected_ret_c = types.c_type(&expected_ret_ty);
    let actual_ret_ty = type_info.fn_c_ret_ty(target_fn);
    let actual_ret_c = types.c_type(&actual_ret_ty);
    if expected_ret_c != actual_ret_c {
        let key = (fn_id, expected_ret_c);
        if !plan.coerced.contains_key(&key) {
            let idx = plan.next_coerce_idx;
            plan.next_coerce_idx += 1;
            let tramp_name = format!("faro_tramp_{}_coerce_{idx}", fn_id.0);
            plan.coerced.insert(
                key,
                CoercedTrampoline {
                    fn_id,
                    expected_ret_ty,
                    tramp_name,
                },
            );
        }
    }
}

fn collect_closure_wrappers(
    program: &MirProgram,
    emitted_fns: &BTreeSet<MirFnId>,
    old_ctx_plan: &OldCtxPlan,
    type_info: &ProgramTypeInfo,
    types: &mut CTypeRegistry,
) -> ClosureWrapperPlan {
    let mut plan = ClosureWrapperPlan {
        wrappers: BTreeMap::new(),
        coerced: BTreeMap::new(),
        next_coerce_idx: 0,
    };
    for func in &program.fns {
        if !emitted_fns.contains(&func.id) {
            continue;
        }
        for bb in &func.blocks {
            for stmt in &bb.stmts {
                match stmt {
                    MirStmt::Assign(dst, rv) => {
                        let dst_ty = resolve_place_ty_static(program, func, type_info, dst);
                        collect_closure_wrappers_in_rvalue(
                            program,
                            old_ctx_plan,
                            type_info,
                            types,
                            rv,
                            dst_ty.as_ref(),
                            &mut plan,
                        );
                    }
                    MirStmt::WriteStatic { name, value } => {
                        let st_ty = program
                            .statics
                            .iter()
                            .find(|s| &s.name == name)
                            .map(|s| &s.ty);
                        collect_closure_wrappers_in_op(
                            program, type_info, types, value, st_ty, &mut plan,
                        );
                    }
                    MirStmt::PushCap { value, .. } => {
                        collect_closure_wrappers_in_op(
                            program, type_info, types, value, None, &mut plan,
                        );
                    }
                    MirStmt::ContractCheck { cond, .. } => {
                        collect_closure_wrappers_in_op(
                            program, type_info, types, cond, None, &mut plan,
                        );
                    }
                    MirStmt::InvariantCheck { value, .. } => {
                        collect_closure_wrappers_in_op(
                            program, type_info, types, value, None, &mut plan,
                        );
                    }
                    MirStmt::DiscardUnique { .. } | MirStmt::PopCap | MirStmt::Nop => {}
                }
            }
            match &bb.terminator {
                Terminator::Return(op) => {
                    collect_closure_wrappers_in_op(
                        program,
                        type_info,
                        types,
                        op,
                        Some(&func.ret_ty),
                        &mut plan,
                    );
                }
                Terminator::Fail(op) => {
                    let err_ty = type_info.fn_err_tys.get(&func.id);
                    collect_closure_wrappers_in_op(
                        program, type_info, types, op, err_ty, &mut plan,
                    );
                }
                Terminator::Branch { cond, .. } => {
                    collect_closure_wrappers_in_op(
                        program, type_info, types, cond, None, &mut plan,
                    );
                }
                Terminator::Call { callee, args, .. } => {
                    let arg_expected_tys: Vec<Option<Ty>> = match callee {
                        MirCallee::Fn(cid) => program
                            .get_fn(*cid)
                            .map(|cf| cf.params.iter().map(|p| Some(p.ty.clone())).collect())
                            .unwrap_or_default(),
                        MirCallee::Indirect(op) => {
                            collect_closure_wrappers_in_op(
                                program, type_info, types, op, None, &mut plan,
                            );
                            match op {
                                Operand::Copy(p) | Operand::Move(p) => {
                                    match resolve_place_ty_static(program, func, type_info, p) {
                                        Some(Ty::Fn { params, .. }) => {
                                            params.into_iter().map(|(_, t)| Some(t)).collect()
                                        }
                                        _ => Vec::new(),
                                    }
                                }
                                Operand::Const(MirConst::FnRef(cid)) => program
                                    .get_fn(*cid)
                                    .map(|cf| {
                                        cf.params.iter().map(|p| Some(p.ty.clone())).collect()
                                    })
                                    .unwrap_or_default(),
                                Operand::Const(_) => Vec::new(),
                            }
                        }
                        _ => Vec::new(),
                    };
                    for (idx, arg) in args.iter().enumerate() {
                        let exp = arg_expected_tys.get(idx).and_then(|o| o.as_ref());
                        collect_closure_wrappers_in_op(
                            program,
                            type_info,
                            types,
                            &arg.operand,
                            exp,
                            &mut plan,
                        );
                    }
                }
                Terminator::Goto(_) | Terminator::Trap { .. } | Terminator::Unreachable => {}
            }
        }
    }
    plan
}

fn collect_closure_wrappers_in_op(
    program: &MirProgram,
    type_info: &ProgramTypeInfo,
    types: &mut CTypeRegistry,
    op: &Operand,
    expected_ty: Option<&Ty>,
    plan: &mut ClosureWrapperPlan,
) {
    if let Operand::Const(MirConst::FnRef(fn_id)) = op {
        plan.wrappers.entry(*fn_id).or_insert(ClosureWrapperInfo {
            cap_count: 0,
            old_owner: None,
        });
        maybe_record_coerced_trampoline(program, type_info, types, plan, *fn_id, expected_ty);
    }
}

fn collect_closure_wrappers_in_rvalue(
    program: &MirProgram,
    old_ctx_plan: &OldCtxPlan,
    type_info: &ProgramTypeInfo,
    types: &mut CTypeRegistry,
    rv: &Rvalue,
    dst_ty: Option<&Ty>,
    plan: &mut ClosureWrapperPlan,
) {
    match rv {
        Rvalue::Closure { fn_id, captures } => {
            plan.wrappers.insert(
                *fn_id,
                ClosureWrapperInfo {
                    cap_count: captures.len(),
                    old_owner: old_ctx_plan.fn_old_owner.get(fn_id).copied(),
                },
            );
            maybe_record_coerced_trampoline(program, type_info, types, plan, *fn_id, dst_ty);
            let closure_fn = program.get_fn(*fn_id);
            for (idx, (_, op)) in captures.iter().enumerate() {
                let cap_ty = closure_fn.and_then(|cf| cf.params.get(idx)).map(|p| &p.ty);
                collect_closure_wrappers_in_op(program, type_info, types, op, cap_ty, plan);
            }
        }
        Rvalue::Use(op) => {
            collect_closure_wrappers_in_op(program, type_info, types, op, dst_ty, plan);
        }
        Rvalue::Unary(_, op)
        | Rvalue::Len(op)
        | Rvalue::Discriminant(op)
        | Rvalue::ExtractField { base: op, .. }
        | Rvalue::MatchTest { scrutinee: op, .. } => {
            collect_closure_wrappers_in_op(program, type_info, types, op, None, plan);
        }
        Rvalue::Binary(_, a, b) => {
            collect_closure_wrappers_in_op(program, type_info, types, a, None, plan);
            collect_closure_wrappers_in_op(program, type_info, types, b, None, plan);
        }
        Rvalue::ArrayRepeat { elem, count } => {
            let elem_ty = match dst_ty {
                Some(Ty::Array(et, _)) => Some(&**et),
                _ => None,
            };
            collect_closure_wrappers_in_op(program, type_info, types, elem, elem_ty, plan);
            collect_closure_wrappers_in_op(program, type_info, types, count, None, plan);
        }
        Rvalue::Tuple(ops) => {
            let elem_tys = match dst_ty {
                Some(Ty::Tuple(ts)) => Some(ts.as_slice()),
                _ => None,
            };
            for (idx, op) in ops.iter().enumerate() {
                let exp = elem_tys.and_then(|ts| ts.get(idx));
                collect_closure_wrappers_in_op(program, type_info, types, op, exp, plan);
            }
        }
        Rvalue::Array(ops) => {
            let elem_ty = match dst_ty {
                Some(Ty::Array(et, _)) => Some(&**et),
                _ => None,
            };
            for op in ops {
                collect_closure_wrappers_in_op(program, type_info, types, op, elem_ty, plan);
            }
        }
        Rvalue::Struct { type_name, fields } => {
            let sdef = program.structs.get(type_name);
            for (fname, op) in fields {
                let fty = sdef
                    .and_then(|s| s.fields.iter().find(|(n, _)| n == fname))
                    .map(|(_, t)| t);
                collect_closure_wrappers_in_op(program, type_info, types, op, fty, plan);
            }
        }
        Rvalue::Enum {
            enum_name,
            variant,
            fields,
        } => {
            let ptys = program
                .enum_payloads
                .get(enum_name)
                .and_then(|m| m.get(variant));
            for (idx, op) in fields.iter().enumerate() {
                let pty = ptys.and_then(|v| v.get(idx));
                collect_closure_wrappers_in_op(program, type_info, types, op, pty, plan);
            }
        }
        Rvalue::WrapOption(Some(op)) => {
            let inner = match dst_ty {
                Some(Ty::Named { name, args }) if name == "Option" => args.first(),
                _ => None,
            };
            collect_closure_wrappers_in_op(program, type_info, types, op, inner, plan);
        }
        Rvalue::WrapResult { is_ok, value } => {
            let inner = match dst_ty {
                Some(Ty::Named { name, args }) if name == "Result" => {
                    if *is_ok {
                        args.first()
                    } else {
                        args.get(1)
                    }
                }
                _ => None,
            };
            collect_closure_wrappers_in_op(program, type_info, types, value, inner, plan);
        }
        _ => {}
    }
}

pub(crate) fn closure_env_needs_drop(
    closure_fn: &MirFn,
    cap_count: usize,
    types: &CTypeRegistry,
) -> bool {
    closure_fn.params[..cap_count]
        .iter()
        .any(|p| types.drop_fn_name(&p.ty).is_some())
}

#[allow(clippy::too_many_arguments)]
fn emit_closure_wrappers(
    program: &MirProgram,
    cap_analysis: &CapAnalysis,
    type_info: &ProgramTypeInfo,
    wrapper_plan: &ClosureWrapperPlan,
    types: &CTypeRegistry,
    fn_names: &BTreeMap<MirFnId, String>,
    freestanding: bool,
    helpers: &mut HelperEmitter<'_>,
    out: &mut String,
) -> Result<(), String> {
    if wrapper_plan.wrappers.is_empty() {
        return Ok(());
    }
    let emit_cap_ctx = !cap_analysis.caps.is_empty();
    out.push_str("/* Closure environments, drop hooks, and trampolines */\n");
    for (&fn_id, info) in &wrapper_plan.wrappers {
        let closure_fn = program
            .get_fn(fn_id)
            .ok_or_else(|| format!("missing closure target function {fn_id}"))?;
        if info.cap_count > closure_fn.params.len() {
            return Err(format!(
                "closure `{}` capture count {} exceeds param count {}",
                closure_fn.name,
                info.cap_count,
                closure_fn.params.len()
            ));
        }
        let cap_params = &closure_fn.params[..info.cap_count];
        let explicit_params = &closure_fn.params[info.cap_count..];
        let c_fn = fn_names
            .get(&fn_id)
            .ok_or_else(|| format!("missing mangled name for closure {fn_id}"))?;
        let ret_ty = type_info.fn_c_ret_ty(closure_fn);
        let ret_c = c_ty_str(types, &ret_ty)?;

        let has_env = !cap_params.is_empty() || info.old_owner.is_some();
        if has_env {
            let env_c = format!("FaroEnv_{}", fn_id.0);
            let _ = writeln!(out, "typedef struct {env_c} {{");
            for (i, cp) in cap_params.iter().enumerate() {
                let cp_c = c_ty_str(types, &cp.ty)?;
                let _ = writeln!(out, "    {cp_c} c{i};");
            }
            if let Some(owner_id) = info.old_owner {
                let _ = writeln!(out, "    const FaroOld_{} *old_ctx;", owner_id.0);
            }
            let _ = writeln!(out, "}} {env_c};\n");

            if !cap_params.is_empty() && closure_env_needs_drop(closure_fn, info.cap_count, types) {
                let _ = writeln!(
                    out,
                    "FARO_MAYBE_UNUSED static void faro_env_drop_{}(void *payload) {{",
                    fn_id.0
                );
                let _ = writeln!(out, "    {env_c} *env = ({env_c} *)payload;");
                for (i, cp) in cap_params.iter().enumerate() {
                    if let Some(drop_fn) = types.drop_fn_name(&cp.ty) {
                        let _ = writeln!(out, "    {drop_fn}(env->c{i});");
                    }
                }
                let _ = writeln!(out, "}}\n");

                if !freestanding {
                    let _ = writeln!(
                        out,
                        "FARO_MAYBE_UNUSED static void faro_env_mark_mt_{}(void *payload) {{",
                        fn_id.0
                    );
                    out.push_str("    if (payload == NULL) {\n        return;\n    }\n");
                    out.push_str("    faro_rc_mark_mt(payload);\n");
                    let _ = writeln!(out, "    {env_c} *env = ({env_c} *)payload;");
                    for (i, cp) in cap_params.iter().enumerate() {
                        if let Some(mark_fn) = types.mark_mt_fn_name(&cp.ty) {
                            let _ = writeln!(out, "    {mark_fn}(env->c{i});");
                        }
                    }
                    let _ = writeln!(out, "}}\n");
                }
            }
        }

        let mut tramp_params = vec!["void *_raw_env".to_string()];
        let mut explicit_arg_exprs = Vec::with_capacity(explicit_params.len());
        for (i, ep) in explicit_params.iter().enumerate() {
            let ep_c = c_ty_str(types, &ep.ty)?;
            let arg_name = format!("arg_{i}");
            if ep.mode == ParamMode::Inout {
                tramp_params.push(format!("{ep_c} *{arg_name}"));
            } else {
                tramp_params.push(format!("{ep_c} {arg_name}"));
            }
            explicit_arg_exprs.push(arg_name);
        }
        if emit_cap_ctx {
            tramp_params.push("FaroCapCtx *faro_caps".to_string());
        }

        let target_uses_caps = emit_cap_ctx
            && cap_analysis.cap_using_fns.contains(&fn_id)
            && !fn_has_external_c_abi(closure_fn);
        let _ = writeln!(
            out,
            "FARO_MAYBE_UNUSED static {ret_c} faro_tramp_{}({}) {{",
            fn_id.0,
            tramp_params.join(", ")
        );
        let mut call_args = Vec::with_capacity(
            closure_fn.params.len()
                + usize::from(info.old_owner.is_some())
                + usize::from(target_uses_caps),
        );
        if !has_env {
            out.push_str("    (void)_raw_env;\n");
        } else {
            let env_c = format!("FaroEnv_{}", fn_id.0);
            let _ = writeln!(out, "    {env_c} *env = ({env_c} *)_raw_env;");
            for (i, cp) in cap_params.iter().enumerate() {
                let expr = match cp.mode {
                    ParamMode::Inout => format!("(&env->c{i})"),
                    ParamMode::Take => {
                        if let Some(dup_fn) = types.dup_fn_name(&cp.ty) {
                            format!("{dup_fn}(env->c{i})")
                        } else {
                            format!("env->c{i}")
                        }
                    }
                    ParamMode::Borrow => format!("env->c{i}"),
                };
                call_args.push(expr);
            }
        }
        if emit_cap_ctx && !target_uses_caps {
            out.push_str("    (void)faro_caps;\n");
        }
        call_args.extend(explicit_arg_exprs.iter().cloned());
        if info.old_owner.is_some() {
            call_args.push("env->old_ctx".to_string());
        }
        if target_uses_caps {
            call_args.push("faro_caps".to_string());
        }
        if fn_returns_c_void(closure_fn) {
            let _ = writeln!(out, "    {c_fn}({});", call_args.join(", "));
            out.push_str("    return ((FaroUnit){0});\n");
        } else {
            let _ = writeln!(out, "    return {c_fn}({});", call_args.join(", "));
        }
        out.push_str("}\n\n");

        for coerced in wrapper_plan.coerced.values().filter(|c| c.fn_id == fn_id) {
            let exp_ret_c = c_ty_str(types, &coerced.expected_ret_ty)?;
            let _ = writeln!(
                out,
                "FARO_MAYBE_UNUSED static {exp_ret_c} {}({}) {{",
                coerced.tramp_name,
                tramp_params.join(", ")
            );
            let mut fwd_args = vec!["_raw_env".to_string()];
            fwd_args.extend(explicit_arg_exprs.iter().cloned());
            if emit_cap_ctx {
                fwd_args.push("faro_caps".to_string());
            }
            let _ = writeln!(
                out,
                "    {ret_c} raw = faro_tramp_{}({});",
                fn_id.0,
                fwd_args.join(", ")
            );
            if !closure_fn.is_fallible && is_result_ty(&coerced.expected_ret_ty) {
                let _ = writeln!(out, "    {exp_ret_c} out = {{0}};");
                out.push_str("    out.is_ok = true;\n");
                out.push_str("    out.u.ok = raw;\n");
                out.push_str("    return out;\n");
            } else if closure_fn.is_fallible && is_result_ty(&coerced.expected_ret_ty) {
                let actual_err_ty = match &ret_ty {
                    Ty::Named { name, args } if name == "Result" && args.len() >= 2 => {
                        args[1].clone()
                    }
                    _ => Ty::Prim(PrimTy::Unit),
                };
                let expected_err_ty = match &coerced.expected_ret_ty {
                    Ty::Named { name, args } if name == "Result" && args.len() >= 2 => {
                        args[1].clone()
                    }
                    _ => Ty::Prim(PrimTy::Unit),
                };
                let coerced_err = coerce_err_expr_with_helpers(
                    program,
                    types,
                    helpers,
                    &closure_fn.name,
                    "raw.u.err",
                    &actual_err_ty,
                    &expected_err_ty,
                )?;
                let _ = writeln!(out, "    {exp_ret_c} out = {{0}};");
                out.push_str("    if (raw.is_ok) {\n");
                out.push_str("        out.is_ok = true;\n");
                out.push_str("        out.u.ok = raw.u.ok;\n");
                out.push_str("    } else {\n");
                out.push_str("        out.is_ok = false;\n");
                let _ = writeln!(out, "        out.u.err = {coerced_err};");
                out.push_str("    }\n");
                out.push_str("    return out;\n");
            } else {
                out.push_str("    return raw;\n");
            }
            out.push_str("}\n\n");
        }
    }
    Ok(())
}

pub(crate) struct HelperEmitter<'a> {
    pub(crate) types: &'a CTypeRegistry,
    pub(crate) freestanding: bool,
    pub(crate) decls: String,
    emitted_str_cmp: bool,
    emitted_shifts: BTreeSet<(bool, String, String)>,
    emitted_eqs: BTreeSet<String>,
    emitted_eu_widens: BTreeSet<(String, String)>,
    pub(crate) emitted_elem_ops: BTreeMap<String, String>,
    pub(crate) emitted_shared_drops: BTreeSet<String>,
    pub(crate) emitted_hash_mix: bool,
    pub(crate) emitted_int_methods: BTreeSet<(String, String)>,
    pub(crate) emitted_atomic_ordering: bool,
    pub(crate) emitted_task_box: bool,
    pub(crate) emitted_task_tramps: BTreeSet<String>,
}

impl<'a> HelperEmitter<'a> {
    fn new(types: &'a CTypeRegistry, freestanding: bool) -> Self {
        Self {
            types,
            freestanding,
            decls: String::new(),
            emitted_str_cmp: false,
            emitted_shifts: BTreeSet::new(),
            emitted_eqs: BTreeSet::new(),
            emitted_eu_widens: BTreeSet::new(),
            emitted_elem_ops: BTreeMap::new(),
            emitted_shared_drops: BTreeSet::new(),
            emitted_hash_mix: false,
            emitted_int_methods: BTreeSet::new(),
            emitted_atomic_ordering: false,
            emitted_task_box: false,
            emitted_task_tramps: BTreeSet::new(),
        }
    }

    fn ensure_eu_widen_helper(
        &mut self,
        src_ty: &Ty,
        dst_ty: &Ty,
        src_errs: &BTreeSet<String>,
    ) -> Result<String, String> {
        let src_c = c_ty_str(self.types, src_ty)?;
        let dst_c = c_ty_str(self.types, dst_ty)?;
        let fn_name = format!("faro_widen_{src_c}_to_{dst_c}");
        if self
            .emitted_eu_widens
            .insert((src_c.clone(), dst_c.clone()))
        {
            let mut body = String::new();
            let _ = writeln!(body, "    {dst_c} out = {{0}};");
            body.push_str("    switch (v.tag) {\n");
            for ename in src_errs {
                let e_tag = mangle_ident(ename);
                let e_field = mangle_field_name(ename);
                let _ = writeln!(
                    body,
                    "        case {src_c}_TAG_{e_tag}:\n\
                     \x20           out.tag = {dst_c}_TAG_{e_tag};\n\
                     \x20           out.u.{e_field} = v.u.{e_field};\n\
                     \x20           return out;"
                );
            }
            body.push_str("        default:\n            return out;\n    }\n");
            let _ = writeln!(
                self.decls,
                "FARO_MAYBE_UNUSED static inline {dst_c} {fn_name}({src_c} v) {{\n{body}}}\n"
            );
        }
        Ok(fn_name)
    }

    fn ensure_str_cmp(&mut self) -> &'static str {
        if !self.emitted_str_cmp {
            self.emitted_str_cmp = true;
            if self.freestanding {
                self.decls.push_str(
                    "FARO_MAYBE_UNUSED static inline int faro_str_cmp(FaroStr a, FaroStr b) {\n\
                     \x20   size_t min_len = a.len < b.len ? a.len : b.len;\n\
                     \x20   for (size_t i = 0u; i < min_len; i += 1u) {\n\
                     \x20       uint8_t ca = (uint8_t)a.data[i];\n\
                     \x20       uint8_t cb = (uint8_t)b.data[i];\n\
                     \x20       if (ca < cb) { return -1; }\n\
                     \x20       if (ca > cb) { return 1; }\n\
                     \x20   }\n\
                     \x20   if (a.len < b.len) { return -1; }\n\
                     \x20   if (a.len > b.len) { return 1; }\n\
                     \x20   return 0;\n\
                     }\n\n",
                );
            } else {
                self.decls.push_str(
                    "FARO_MAYBE_UNUSED static inline int faro_str_cmp(FaroStr a, FaroStr b) {\n\
                     \x20   size_t min_len = a.len < b.len ? a.len : b.len;\n\
                     \x20   if (min_len > 0u) {\n\
                     \x20       int c = memcmp(a.data, b.data, min_len);\n\
                     \x20       if (c != 0) {\n\
                     \x20           return c;\n\
                     \x20       }\n\
                     \x20   }\n\
                     \x20   if (a.len < b.len) { return -1; }\n\
                     \x20   if (a.len > b.len) { return 1; }\n\
                     \x20   return 0;\n\
                     }\n\n",
                );
            }
        }
        "faro_str_cmp"
    }

    fn ensure_shift_helper(
        &mut self,
        is_shl: bool,
        lhs_prim: PrimTy,
        rhs_prim: PrimTy,
    ) -> Result<String, String> {
        let int_spec = |prim: PrimTy| -> Result<
            (&'static str, &'static str, &'static str, u32, bool),
            String,
        > {
            match prim {
                PrimTy::I8 => Ok(("i8", "int8_t", "uint8_t", 8u32, true)),
                PrimTy::I16 => Ok(("i16", "int16_t", "uint16_t", 16u32, true)),
                PrimTy::I32 => Ok(("i32", "int32_t", "uint32_t", 32u32, true)),
                PrimTy::I64 => Ok(("i64", "int64_t", "uint64_t", 64u32, true)),
                PrimTy::Isize => Ok(("isize", "intptr_t", "uintptr_t", 0u32, true)),
                PrimTy::U8 => Ok(("u8", "uint8_t", "uint8_t", 8u32, false)),
                PrimTy::U16 => Ok(("u16", "uint16_t", "uint16_t", 16u32, false)),
                PrimTy::U32 => Ok(("u32", "uint32_t", "uint32_t", 32u32, false)),
                PrimTy::U64 => Ok(("u64", "uint64_t", "uint64_t", 64u32, false)),
                PrimTy::Usize => Ok(("usize", "size_t", "size_t", 0u32, false)),
                other => Err(format!(
                    "shift unsupported on type {}",
                    Ty::Prim(other).display()
                )),
            }
        };
        let (lhs_suffix, lhs_c_ty, lhs_u_ty, lhs_bits, lhs_signed) = int_spec(lhs_prim)?;
        let (rhs_suffix, rhs_c_ty, _, _, rhs_signed) = int_spec(rhs_prim)?;
        let op_name = if is_shl { "shl" } else { "shr" };
        let fn_name = format!("faro_{op_name}_{lhs_suffix}_{rhs_suffix}");
        if self
            .emitted_shifts
            .insert((is_shl, lhs_suffix.to_string(), rhs_suffix.to_string()))
        {
            let bits_expr = if lhs_bits == 0 {
                format!("(uint64_t)(sizeof({lhs_c_ty}) * 8u)")
            } else {
                format!("UINT64_C({lhs_bits})")
            };
            let range_check = if rhs_signed {
                format!("if (shift < 0 || (uint64_t)shift >= {bits_expr})")
            } else {
                format!("if ((uint64_t)shift >= {bits_expr})")
            };
            let trap_msg = if is_shl {
                "\"shift left overflow\""
            } else {
                "\"shift right overflow\""
            };
            let shift_op = if is_shl {
                format!(
                    "    unsigned int s = (unsigned int)shift;\n\
                     \x20   return ({lhs_c_ty})(((uint64_t)({lhs_u_ty})a) << s);\n"
                )
            } else if lhs_signed {
                format!(
                    "    unsigned int s = (unsigned int)shift;\n\
                     \x20   if (a >= 0) {{\n\
                     \x20       return ({lhs_c_ty})(((uint64_t)({lhs_u_ty})a) >> s);\n\
                     \x20   }}\n\
                     \x20   {lhs_u_ty} inv = ({lhs_u_ty})(~((uint64_t)({lhs_u_ty})a));\n\
                     \x20   return ({lhs_c_ty})(~(((uint64_t)inv) >> s));\n"
                )
            } else {
                format!(
                    "    unsigned int s = (unsigned int)shift;\n\
                     \x20   return ({lhs_c_ty})(((uint64_t)({lhs_u_ty})a) >> s);\n"
                )
            };
            let _ = writeln!(
                self.decls,
                "FARO_MAYBE_UNUSED static inline {lhs_c_ty} {fn_name}({lhs_c_ty} a, {rhs_c_ty} shift, const char *file, uint32_t offset) {{\n\
                 \x20   {range_check} {{\n\
                 \x20       faro_trap(\"shift_overflow\", {trap_msg}, file, offset);\n\
                 \x20   }}\n\
                 {shift_op}}}\n"
            );
        }
        Ok(fn_name)
    }

    pub(crate) fn emit_eq_expr(
        &mut self,
        program: &MirProgram,
        ty: &Ty,
        lhs: &str,
        rhs: &str,
    ) -> Result<String, String> {
        let ty = normalize_ty(ty);
        match &ty {
            Ty::Prim(p) => match p {
                PrimTy::Unit | PrimTy::Never => Ok(format!("((void)({lhs}), (void)({rhs}), true)")),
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
                | PrimTy::F64 => Ok(format!("(({lhs}) == ({rhs}))")),
                PrimTy::String | PrimTy::Str | PrimTy::StaticStr => {
                    Ok(format!("faro_str_eq({lhs}, {rhs})"))
                }
            },
            Ty::StrLit => Ok(format!("faro_str_eq({lhs}, {rhs})")),
            Ty::Tuple(elems) if elems.is_empty() => {
                Ok(format!("((void)({lhs}), (void)({rhs}), true)"))
            }
            Ty::Named { name, args } => match name.as_str() {
                "String" | "str" => Ok(format!("faro_str_eq({lhs}, {rhs})")),
                "Handle" => {
                    let fn_name = self.ensure_composite_eq(program, &ty)?;
                    Ok(format!("{fn_name}({lhs}, {rhs})"))
                }
                "Ref" | "MutRef" | "Ptr" | "MutPtr" => Ok(format!("(({lhs}) == ({rhs}))")),
                "Option" if args.is_empty() => Ok(format!("((void)({lhs}), (void)({rhs}), true)")),
                "Result" if args.len() < 2 => Ok(format!("((void)({lhs}), (void)({rhs}), true)")),
                "Option" | "Result" | "Shared" => {
                    let fn_name = self.ensure_composite_eq(program, &ty)?;
                    Ok(format!("{fn_name}({lhs}, {rhs})"))
                }
                "Vec" | "Bytes" | "Slice" | "StaticSlice" => {
                    let elem_ty = if name == "Bytes" {
                        Ty::Prim(PrimTy::U8)
                    } else {
                        args.first().cloned().ok_or_else(|| {
                            format!(
                                "collection `{}` missing element type for equality",
                                ty.display()
                            )
                        })?
                    };
                    let fn_name =
                        self.ensure_seq_eq(program, name == "Vec" || name == "Bytes", &elem_ty)?;
                    Ok(format!("{fn_name}({lhs}, {rhs})"))
                }
                "Map" | "Store" | "MutSlice" | "View" | "Atomic" | "Volatile" | "Mmio"
                | "Signal" | "TaskScope" => Err(format!(
                    "equality on `{}` is not supported in C11 codegen",
                    ty.display()
                )),
                _ => {
                    if let Some(variants) = program.enums.get(name) {
                        let payloads = program.enum_payloads.get(name);
                        let has_payload = variants.iter().any(|v| {
                            payloads
                                .and_then(|p| p.get(v))
                                .is_some_and(|ts| !ts.is_empty())
                        });
                        if !has_payload {
                            return Ok(format!("(({lhs}) == ({rhs}))"));
                        }
                    } else if matches!(name.as_str(), "AllocErr" | "Ordering" | "IoErr") {
                        return Ok(format!("(({lhs}) == ({rhs}))"));
                    }
                    let fn_name = self.ensure_composite_eq(program, &ty)?;
                    Ok(format!("{fn_name}({lhs}, {rhs})"))
                }
            },
            Ty::Tuple(_) | Ty::Array(_, _) | Ty::Range(_) | Ty::ErrorUnion(_) => {
                let fn_name = self.ensure_composite_eq(program, &ty)?;
                Ok(format!("{fn_name}({lhs}, {rhs})"))
            }
            _ => Err(format!(
                "equality on type `{}` is not supported in Task 1 C11 codegen",
                ty.display()
            )),
        }
    }

    fn ensure_composite_eq(&mut self, program: &MirProgram, ty: &Ty) -> Result<String, String> {
        let c_ty = c_ty_str(self.types, ty)?;
        let safe_id = mangle_ident(&crate::builtins::canonical_elem_type_key(ty));
        let fn_name = format!("faro_eq_{safe_id}");
        if !self.emitted_eqs.insert(fn_name.clone()) {
            return Ok(fn_name);
        }
        let _ = writeln!(
            self.decls,
            "FARO_MAYBE_UNUSED static inline bool {fn_name}({c_ty} a, {c_ty} b);"
        );

        let mut body = String::new();
        match ty {
            Ty::Named { name, args } if name == "Handle" => {
                let _ = args;
                body.push_str("    return a.index == b.index && a.gen == b.gen;\n");
            }
            Ty::Named { name, args } if name == "Shared" => {
                let inner = args
                    .first()
                    .ok_or_else(|| "Shared missing inner type".to_string())?;
                let inner_c = c_ty_str(self.types, inner)?;
                let eq = self.emit_eq_expr(
                    program,
                    inner,
                    &format!("(*(const {inner_c} *)faro_shared_get(a.ptr))"),
                    &format!("(*(const {inner_c} *)faro_shared_get(b.ptr))"),
                )?;
                let _ = writeln!(body, "    return {eq};");
            }
            Ty::Named { name, args } if name == "Option" => {
                let inner = args
                    .first()
                    .ok_or_else(|| "Option missing inner type".to_string())?;
                body.push_str("    if (a.is_some != b.is_some) {\n        return false;\n    }\n");
                body.push_str("    if (!a.is_some) {\n        return true;\n    }\n");
                let eq = self.emit_eq_expr(program, inner, "a.value", "b.value")?;
                let _ = writeln!(body, "    return {eq};");
            }
            Ty::Named { name, args } if name == "Result" => {
                let ok = args
                    .first()
                    .ok_or_else(|| "Result missing ok type".to_string())?;
                let err = args
                    .get(1)
                    .ok_or_else(|| "Result missing err type".to_string())?;
                body.push_str("    if (a.is_ok != b.is_ok) {\n        return false;\n    }\n");
                let eq_ok = self.emit_eq_expr(program, ok, "a.u.ok", "b.u.ok")?;
                let eq_err = self.emit_eq_expr(program, err, "a.u.err", "b.u.err")?;
                let _ = writeln!(
                    body,
                    "    if (a.is_ok) {{\n        return {eq_ok};\n    }}\n    return {eq_err};"
                );
            }
            Ty::Range(inner) => {
                let eq_s = self.emit_eq_expr(program, inner, "a.start", "b.start")?;
                let eq_e = self.emit_eq_expr(program, inner, "a.end", "b.end")?;
                let _ = writeln!(body, "    return {eq_s} && {eq_e};");
            }
            Ty::Tuple(elems) => {
                for (i, ety) in elems.iter().enumerate() {
                    let lhs = format!("a.f{i}");
                    let rhs = format!("b.f{i}");
                    let eq = self.emit_eq_expr(program, ety, &lhs, &rhs)?;
                    let _ = writeln!(body, "    if (!({eq})) {{ return false; }}");
                }
                body.push_str("    return true;\n");
            }
            Ty::Array(elem, len) => {
                if *len == 0 {
                    body.push_str("    (void)a;\n    (void)b;\n    return true;\n");
                } else {
                    let eq = self.emit_eq_expr(program, elem, "a.data[i]", "b.data[i]")?;
                    let _ = writeln!(
                        body,
                        "    for (size_t i = 0u; i < {len}u; i += 1u) {{\n        if (!({eq})) {{ return false; }}\n    }}\n    return true;"
                    );
                }
            }
            Ty::Named { name, .. } => {
                if let Some(sdef) = program.structs.get(name) {
                    if sdef.fields.is_empty() {
                        body.push_str("    (void)a;\n    (void)b;\n    return true;\n");
                    } else {
                        for (fname, fty) in &sdef.fields {
                            let cf = mangle_field_name(fname);
                            let lhs = format!("a.{cf}");
                            let rhs = format!("b.{cf}");
                            let eq = self.emit_eq_expr(program, fty, &lhs, &rhs)?;
                            let _ = writeln!(body, "    if (!({eq})) {{ return false; }}");
                        }
                        body.push_str("    return true;\n");
                    }
                } else if let Some(fields) = builtin_struct_fields(name) {
                    for (fname, fty) in &fields {
                        let cf = mangle_field_name(fname);
                        let lhs = format!("a.{cf}");
                        let rhs = format!("b.{cf}");
                        let eq = self.emit_eq_expr(program, fty, &lhs, &rhs)?;
                        let _ = writeln!(body, "    if (!({eq})) {{ return false; }}");
                    }
                    body.push_str("    return true;\n");
                } else if let Some(variants) = program.enums.get(name) {
                    let payloads = program.enum_payloads.get(name);
                    body.push_str("    if (a.tag != b.tag) {\n        return false;\n    }\n");
                    body.push_str("    switch (a.tag) {\n");
                    for var in variants {
                        let Some(ptys) = payloads.and_then(|p| p.get(var)) else {
                            continue;
                        };
                        if ptys.is_empty() {
                            continue;
                        }
                        let v_tag = mangle_ident(var);
                        let v_field = mangle_field_name(var);
                        let _ = writeln!(body, "        case {c_ty}_TAG_{v_tag}:");
                        for (i, pty) in ptys.iter().enumerate() {
                            let lhs = format!("a.u.{v_field}.f{i}");
                            let rhs = format!("b.u.{v_field}.f{i}");
                            let eq = self.emit_eq_expr(program, pty, &lhs, &rhs)?;
                            let _ = writeln!(body, "            if (!({eq})) {{ return false; }}");
                        }
                        body.push_str("            return true;\n");
                    }
                    body.push_str("        default:\n            return true;\n    }\n");
                } else {
                    return Err(format!("equality unsupported for `{name}`"));
                }
            }
            Ty::ErrorUnion(errs) => {
                body.push_str("    if (a.tag != b.tag) {\n        return false;\n    }\n");
                body.push_str("    switch (a.tag) {\n");
                for ename in errs {
                    let e_tag = mangle_ident(ename);
                    let e_field = mangle_field_name(ename);
                    let ety = Ty::Named {
                        name: ename.clone(),
                        args: Vec::new(),
                    };
                    let eq = self.emit_eq_expr(
                        program,
                        &ety,
                        &format!("a.u.{e_field}"),
                        &format!("b.u.{e_field}"),
                    )?;
                    let _ = writeln!(
                        body,
                        "        case {c_ty}_TAG_{e_tag}:\n            return {eq};"
                    );
                }
                body.push_str("        default:\n            return true;\n    }\n");
            }
            _ => {
                return Err(format!("equality unsupported for `{}`", ty.display()));
            }
        }

        let _ = writeln!(
            self.decls,
            "FARO_MAYBE_UNUSED static inline bool {fn_name}({c_ty} a, {c_ty} b) {{\n{body}}}\n"
        );
        Ok(fn_name)
    }

    fn ensure_seq_eq(
        &mut self,
        program: &MirProgram,
        is_vec: bool,
        elem_ty: &Ty,
    ) -> Result<String, String> {
        let elem_norm = normalize_ty(elem_ty);
        let elem_c = c_ty_str(self.types, &elem_norm)?;
        let safe_elem = mangle_ident(&crate::builtins::canonical_elem_type_key(&elem_norm));
        let kind = if is_vec { "vec" } else { "slice" };
        let fn_name = format!("faro_eq_{kind}_{safe_elem}");
        if !self.emitted_eqs.insert(fn_name.clone()) {
            return Ok(fn_name);
        }
        let seq_c = if is_vec { "FaroVec" } else { "FaroSlice" };
        let _ = writeln!(
            self.decls,
            "FARO_MAYBE_UNUSED static inline bool {fn_name}({seq_c} a, {seq_c} b);"
        );

        let elem_eq = self.emit_eq_expr(program, &elem_norm, "ea", "eb")?;
        let body = if is_vec {
            format!(
                "    size_t la = faro_vec_len(a);\n\
                 \x20   size_t lb = faro_vec_len(b);\n\
                 \x20   if (la != lb) {{ return false; }}\n\
                 \x20   for (size_t i = 0u; i < la; i += 1u) {{\n\
                 \x20       {elem_c} ea = *(const {elem_c} *)faro_vec_get(a, i, \"\", 0u);\n\
                 \x20       {elem_c} eb = *(const {elem_c} *)faro_vec_get(b, i, \"\", 0u);\n\
                 \x20       if (!({elem_eq})) {{ return false; }}\n\
                 \x20   }}\n\
                 \x20   return true;\n"
            )
        } else {
            format!(
                "    if (a.len != b.len) {{ return false; }}\n\
                 \x20   for (size_t i = 0u; i < a.len; i += 1u) {{\n\
                 \x20       {elem_c} ea = ((const {elem_c} *)a.ptr)[i];\n\
                 \x20       {elem_c} eb = ((const {elem_c} *)b.ptr)[i];\n\
                 \x20       if (!({elem_eq})) {{ return false; }}\n\
                 \x20   }}\n\
                 \x20   return true;\n"
            )
        };
        let _ = writeln!(
            self.decls,
            "FARO_MAYBE_UNUSED static inline bool {fn_name}({seq_c} a, {seq_c} b) {{\n{body}}}\n"
        );
        Ok(fn_name)
    }
}

pub(crate) fn normalize_ty(ty: &Ty) -> Ty {
    match ty {
        Ty::IntVar => Ty::Prim(PrimTy::I64),
        Ty::FloatVar => Ty::Prim(PrimTy::F64),
        Ty::StrLit => Ty::Prim(PrimTy::String),
        other => other.clone(),
    }
}

pub(crate) struct DecreasesVar {
    key_bb: BlockId,
    index: usize,
    is_u64: bool,
    loop_blocks: BTreeSet<BlockId>,
}

pub(crate) struct FnEmitCtx<'a, 'b> {
    pub(crate) program: &'a MirProgram,
    pub(crate) func: &'a MirFn,
    pub(crate) freestanding: bool,
    pub(crate) contract_mode: ContractMode,
    old_ctx_plan: &'a OldCtxPlan,
    pub(crate) cap_analysis: &'a CapAnalysis,
    pub(crate) dynamic_ops: &'a BTreeMap<String, Vec<DynamicVtableOp>>,
    pub(crate) cap_stack_plan: FnCapStackPlan,
    pub(crate) type_info: &'a ProgramTypeInfo,
    pub(crate) types: &'a CTypeRegistry,
    pub(crate) closure_wrappers: &'a ClosureWrapperPlan,
    pub(crate) fn_names: &'a BTreeMap<MirFnId, String>,
    pub(crate) helpers: &'b mut HelperEmitter<'a>,
    pub(crate) param_map: BTreeMap<LocalId, &'a MirParam>,
    narrow_at_block_entry: BTreeMap<BlockId, BTreeMap<String, NarrowFact>>,
    pub(crate) error_side_at_block_entry: BTreeMap<BlockId, BTreeSet<LocalId>>,
    pub(crate) cur_error_side: BTreeSet<LocalId>,
    static_aliases_at_block_entry: BTreeMap<BlockId, BTreeMap<LocalId, String>>,
    pub(crate) cur_static_aliases: BTreeMap<LocalId, String>,
    const_strs_at_block_entry: BTreeMap<BlockId, BTreeMap<LocalId, String>>,
    pub(crate) cur_const_strs: BTreeMap<LocalId, String>,
    pub(crate) eu_checked_locals: BTreeSet<LocalId>,
    pub(crate) slice_bufs: Vec<(String, Ty, usize, bool)>,
    decreases_vars: BTreeMap<(BlockId, usize), DecreasesVar>,
    pub(crate) cur_bb: BlockId,
    pub(crate) tmp_seq: usize,
}

impl<'a, 'b> FnEmitCtx<'a, 'b> {
    pub(crate) fn next_tmp(&mut self, prefix: &str) -> String {
        let id = self.tmp_seq;
        self.tmp_seq += 1;
        format!("faro_{prefix}_{id}")
    }

    pub(crate) fn fn_uses_caps(&self, fn_id: MirFnId) -> bool {
        !self.cap_analysis.caps.is_empty()
            && self.cap_analysis.cap_using_fns.contains(&fn_id)
            && self
                .program
                .get_fn(fn_id)
                .is_none_or(|f| !fn_has_external_c_abi(f))
    }

    pub(crate) fn lower_atomic_ptr_arg(
        &mut self,
        arg: &faro_mir::MirArg,
        span: &Span,
        out: &mut String,
    ) -> Result<(String, Ty), String> {
        if let Some(inout_place) = &arg.inout_place {
            let (p_expr, p_ty) = self.lower_place_expr_cur_mut(inout_place, span, out, "    ")?;
            return Ok((format!("(&({p_expr}))"), p_ty));
        }
        if let Operand::Copy(place) | Operand::Move(place) = &arg.operand {
            if let Some(static_name) = self.cur_static_aliases.get(&place.local).cloned() {
                let st_ty = self
                    .program
                    .statics
                    .iter()
                    .find(|s| s.name == static_name)
                    .map(|s| s.ty.clone())
                    .ok_or_else(|| format!("undefined static `{static_name}`"))?;
                let gname = static_global_c_name(&static_name);
                if place.projections.is_empty() {
                    return Ok((format!("&{gname}"), st_ty));
                }
                let (p_expr, p_ty) = self.lower_place_projections(
                    gname,
                    st_ty,
                    &place.projections,
                    true,
                    span,
                    out,
                    "    ",
                )?;
                return Ok((format!("(&({p_expr}))"), p_ty));
            }
            let (p_expr, p_ty) = self.lower_place_expr_cur_mut(place, span, out, "    ")?;
            return Ok((format!("(&({p_expr}))"), p_ty));
        }
        let arg_ty = normalize_ty(&self.resolve_operand_ty_cur(&arg.operand)?);
        let arg_expr = self.lower_operand_expr_cur(&arg.operand, None, span, out, "    ")?;
        let c_ty = c_ty_str(self.types, &arg_ty)?;
        let tmp = self.next_tmp("atomic_tmp");
        let _ = writeln!(out, "    {c_ty} {tmp} = {arg_expr};");
        Ok((format!("(&{tmp})"), arg_ty))
    }

    pub(crate) fn closure_extra_param_sig(&self) -> &'static str {
        if self.cap_analysis.caps.is_empty() {
            ""
        } else {
            ", FaroCapCtx *"
        }
    }

    pub(crate) fn closure_extra_arg(&self) -> &'static str {
        if self.cap_analysis.caps.is_empty() {
            ""
        } else if self.cap_analysis.cap_using_fns.contains(&self.func.id) {
            ", faro_caps"
        } else {
            ", NULL"
        }
    }

    fn local_lvalue(&self, local: LocalId) -> String {
        match self.param_map.get(&local) {
            Some(p) if p.mode == ParamMode::Inout => format!("(*p_{})", local.0),
            Some(_) => format!("p_{}", local.0),
            None => format!("l_{}", local.0),
        }
    }

    fn local_lvalue_cur(&self, local: LocalId) -> String {
        if self.cur_error_side.contains(&local) {
            format!("l_{}_err", local.0)
        } else {
            self.local_lvalue(local)
        }
    }

    fn local_ty(&self, local: LocalId) -> Result<&Ty, String> {
        if local.0 >= self.func.locals.len() {
            return Err(format!("invalid local {local} in `{}`", self.func.name));
        }
        Ok(self.type_info.effective_local_ty(self.func, local))
    }

    fn local_ty_cur(&self, local: LocalId) -> Result<Ty, String> {
        if self.cur_error_side.contains(&local) {
            if let Some(err_ty) = self.type_info.call_dual_err_tys.get(&(self.func.id, local)) {
                return Ok(err_ty.clone());
            }
        }
        Ok(self.local_ty(local)?.clone())
    }

    fn step_place_ty(&self, mut ty: Ty, projections: &[Projection]) -> Result<Ty, String> {
        for proj in projections {
            ty = match proj {
                Projection::Field(fname) => match &ty {
                    Ty::Named { name, args } if name == "Mmio" => {
                        let inner = args.first().ok_or_else(|| {
                            format!("Mmio missing inner struct type in field `{fname}`")
                        })?;
                        let Ty::Named { name: sname, .. } = inner else {
                            return Err(format!(
                                "field `{fname}` on non-struct Mmio `{}`",
                                inner.display()
                            ));
                        };
                        let sdef = self.program.structs.get(sname).ok_or_else(|| {
                            format!("unknown struct `{sname}` in field projection `{fname}`")
                        })?;
                        sdef.fields
                            .iter()
                            .find(|(f, _)| f == fname)
                            .map(|(_, fty)| fty.clone())
                            .ok_or_else(|| format!("missing field `{fname}` on struct `{sname}`"))?
                    }
                    Ty::Named { name, .. } => {
                        if let Some(sdef) = self.program.structs.get(name) {
                            sdef.fields
                                .iter()
                                .find(|(f, _)| f == fname)
                                .map(|(_, fty)| fty.clone())
                                .ok_or_else(|| {
                                    format!("missing field `{fname}` on struct `{name}`")
                                })?
                        } else if let Some(fty) = builtin_struct_field_ty(name, fname) {
                            fty
                        } else {
                            return Err(format!(
                                "unknown struct `{name}` in field projection `{fname}`"
                            ));
                        }
                    }
                    _ => {
                        return Err(format!(
                            "field projection `{fname}` on non-struct type `{}`",
                            ty.display()
                        ));
                    }
                },
                Projection::TupleIndex(idx) => match &ty {
                    Ty::Tuple(elems) => elems.get(*idx).cloned().ok_or_else(|| {
                        format!("tuple index {idx} out of range on `{}`", ty.display())
                    })?,
                    _ => {
                        return Err(format!(
                            "tuple index projection on non-tuple `{}`",
                            ty.display()
                        ));
                    }
                },
                Projection::Index(_) => match &ty {
                    Ty::Array(elem, _) => (**elem).clone(),
                    Ty::Named { name, args }
                        if matches!(
                            name.as_str(),
                            "Vec" | "Slice" | "MutSlice" | "StaticSlice"
                        ) =>
                    {
                        args.first()
                            .cloned()
                            .ok_or_else(|| format!("collection `{name}` missing element type"))?
                    }
                    Ty::Named { name, .. }
                        if matches!(name.as_str(), "Bytes" | "String" | "str") =>
                    {
                        Ty::Prim(PrimTy::U8)
                    }
                    Ty::Prim(PrimTy::String | PrimTy::Str | PrimTy::StaticStr) | Ty::StrLit => {
                        Ty::Prim(PrimTy::U8)
                    }
                    _ => {
                        return Err(format!("cannot index type `{}`", ty.display()));
                    }
                },
                Projection::Deref => match &ty {
                    Ty::Named { name, args }
                        if matches!(
                            name.as_str(),
                            "Ref" | "MutRef" | "Ptr" | "MutPtr" | "Shared"
                        ) =>
                    {
                        args.first()
                            .cloned()
                            .ok_or_else(|| format!("pointer/ref `{name}` missing inner type"))?
                    }
                    _ => {
                        return Err(format!("cannot deref type `{}`", ty.display()));
                    }
                },
            };
        }
        Ok(ty)
    }

    fn resolve_place_ty_cur(&self, place: &Place) -> Result<Ty, String> {
        let base = self.local_ty_cur(place.local)?;
        self.step_place_ty(base, &place.projections)
    }

    pub(crate) fn resolve_operand_ty_cur(&self, op: &Operand) -> Result<Ty, String> {
        match op {
            Operand::Copy(place) | Operand::Move(place) => self.resolve_place_ty_cur(place),
            Operand::Const(c) => Ok(match c {
                MirConst::Unit => Ty::Prim(PrimTy::Unit),
                MirConst::Bool(_) => Ty::Prim(PrimTy::Bool),
                MirConst::Char(_) => Ty::Prim(PrimTy::Char),
                MirConst::Int(_, ty) | MirConst::Float(_, ty) => normalize_ty(ty),
                MirConst::Str(_) => Ty::Prim(PrimTy::String),
                MirConst::FnRef(id) => {
                    let f = self
                        .program
                        .get_fn(*id)
                        .ok_or_else(|| format!("invalid fn ref {id}"))?;
                    let params = f.params.iter().map(|p| (p.mode, p.ty.clone())).collect();
                    let mut ret = faro_types::ty::RetTy::pure(f.ret_ty.clone());
                    if f.is_fallible {
                        if let Some(err_ty) = self.type_info.fn_err_tys.get(id) {
                            match err_ty {
                                Ty::Named { name, .. }
                                    if is_known_enum_name(self.program, name) =>
                                {
                                    ret.errors.insert(name.clone());
                                }
                                Ty::ErrorUnion(es) => {
                                    ret.errors.extend(es.iter().cloned());
                                }
                                _ => {}
                            }
                        }
                    }
                    Ty::Fn {
                        params,
                        ret: Box::new(ret),
                        uses: Vec::new(),
                    }
                }
            }),
        }
    }

    fn tramp_name_for_fn(&self, fn_id: MirFnId, expected_ty: Option<&Ty>) -> String {
        if let Some(Ty::Fn { ret, .. }) = expected_ty.map(normalize_ty) {
            let expected_ret_ty = ret_ty_for_fn_ty(&ret);
            if let Some(exp_c) = self.types.c_type_of(&expected_ret_ty) {
                if let Some(coerced) = self.closure_wrappers.coerced.get(&(fn_id, exp_c)) {
                    return coerced.tramp_name.clone();
                }
            }
        }
        format!("faro_tramp_{}", fn_id.0)
    }

    fn emit_const_with_expected(
        &self,
        c: &MirConst,
        expected_ty: Option<&Ty>,
    ) -> Result<String, String> {
        match c {
            MirConst::Unit => Ok("((FaroUnit){0})".to_string()),
            MirConst::Bool(b) => Ok(if *b { "true" } else { "false" }.to_string()),
            MirConst::Char(ch) => Ok(format!("UINT32_C({})", *ch as u32)),
            MirConst::Int(v, ty) => format_int_const(*v, ty),
            MirConst::Float(v, ty) => format_float_const(*v, ty),
            MirConst::Str(s) => {
                let lit = c_string_literal(s);
                Ok(format!("faro_str_static({lit}, {}u)", s.len()))
            }
            MirConst::FnRef(id) => {
                let tramp = self.tramp_name_for_fn(*id, expected_ty);
                Ok(format!(
                    "((FaroClosure){{ .fn_ptr = (void (*)(void)){tramp}, .env = NULL, .mark_mt = NULL }})"
                ))
            }
        }
    }

    /// Emits index bounds checks into `out` (binding each `Projection::Index` to a temp `size_t`
    /// variable) and returns the read-only C expression for `place` alongside its resolved `Ty`.
    pub(crate) fn lower_place_expr_cur(
        &mut self,
        place: &Place,
        span: &Span,
        out: &mut String,
        indent: &str,
    ) -> Result<(String, Ty), String> {
        let expr = self.local_lvalue_cur(place.local);
        let ty = self.local_ty_cur(place.local)?;
        self.lower_place_projections(expr, ty, &place.projections, false, span, out, indent)
    }

    /// Emits index bounds checks (and CoW `faro_vec_get_mut` for `Vec`/`Bytes` indexing)
    /// and returns an assignable C11 lvalue expression for `place` alongside its resolved `Ty`.
    pub(crate) fn lower_place_expr_cur_mut(
        &mut self,
        place: &Place,
        span: &Span,
        out: &mut String,
        indent: &str,
    ) -> Result<(String, Ty), String> {
        let expr = self.local_lvalue_cur(place.local);
        let ty = self.local_ty_cur(place.local)?;
        self.lower_place_projections(expr, ty, &place.projections, true, span, out, indent)
    }

    fn lower_place_expr_normal_mut(
        &mut self,
        place: &Place,
        span: &Span,
        out: &mut String,
        indent: &str,
    ) -> Result<(String, Ty), String> {
        let expr = self.local_lvalue(place.local);
        let ty = self.local_ty(place.local)?.clone();
        self.lower_place_projections(expr, ty, &place.projections, true, span, out, indent)
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_place_projections(
        &mut self,
        mut expr: String,
        mut ty: Ty,
        projections: &[Projection],
        is_mut: bool,
        span: &Span,
        out: &mut String,
        indent: &str,
    ) -> Result<(String, Ty), String> {
        for proj in projections {
            match proj {
                Projection::Field(fname) => {
                    let cf = mangle_field_name(fname);
                    let is_mmio = matches!(&ty, Ty::Named { name, .. } if name == "Mmio");
                    if is_mmio {
                        expr = format!("({expr}->{cf})");
                    } else {
                        expr = format!("({expr}.{cf})");
                    }
                    let struct_ty = if is_mmio {
                        match &ty {
                            Ty::Named { args, .. } => args.first().cloned().ok_or_else(|| {
                                format!("Mmio missing inner struct type in field `{fname}`")
                            })?,
                            _ => unreachable!(),
                        }
                    } else {
                        ty
                    };
                    ty = match &struct_ty {
                        Ty::Named { name, .. } => {
                            if let Some(sdef) = self.program.structs.get(name) {
                                sdef.fields
                                    .iter()
                                    .find(|(f, _)| f == fname)
                                    .map(|(_, fty)| fty.clone())
                                    .ok_or_else(|| format!("missing field `{fname}` on `{name}`"))?
                            } else if let Some(fty) = builtin_struct_field_ty(name, fname) {
                                fty
                            } else {
                                return Err(format!("unknown struct `{name}` in field `{fname}`"));
                            }
                        }
                        _ => {
                            return Err(format!(
                                "field `{fname}` on non-struct `{}`",
                                struct_ty.display()
                            ));
                        }
                    };
                }
                Projection::TupleIndex(idx) => {
                    expr = format!("({expr}.f{idx})");
                    ty = match &ty {
                        Ty::Tuple(elems) => elems.get(*idx).cloned().ok_or_else(|| {
                            format!("tuple index {idx} out of range on `{}`", ty.display())
                        })?,
                        _ => {
                            return Err(format!("tuple index on non-tuple `{}`", ty.display()));
                        }
                    };
                }
                Projection::Deref => {
                    let inner = match &ty {
                        Ty::Named { name, args }
                            if matches!(name.as_str(), "Ref" | "MutRef" | "Ptr" | "MutPtr") =>
                        {
                            expr = format!("(*({expr}))");
                            args.first()
                                .cloned()
                                .ok_or_else(|| format!("pointer `{name}` missing inner type"))?
                        }
                        Ty::Named { name, args } if name == "Shared" => {
                            let inner_ty = args
                                .first()
                                .cloned()
                                .ok_or_else(|| "Shared missing inner type".to_string())?;
                            let inner_c = c_ty_str(self.types, &inner_ty)?;
                            expr = format!("(*(const {inner_c} *)faro_shared_get(({expr}).ptr))");
                            inner_ty
                        }
                        _ => {
                            return Err(format!("cannot deref `{}` in C11 codegen", ty.display()));
                        }
                    };
                    ty = inner;
                }
                Projection::Index(idx_op) => {
                    let idx_expr = self.lower_operand_expr_cur(idx_op, None, span, out, indent)?;
                    let idx_var = self.next_tmp("idx");
                    let _ = writeln!(out, "{indent}size_t {idx_var} = (size_t)({idx_expr});");
                    let file_lit = c_string_literal(&span.file);
                    let offset = span.start as u32;
                    match &ty {
                        Ty::Array(elem, len) => {
                            let _ = writeln!(
                                out,
                                "{indent}faro_slice_bounds_check({idx_var}, {len}u, {file_lit}, {offset}u);"
                            );
                            if *len == 0 {
                                let elem_c = c_ty_str(self.types, elem)?;
                                let elem_zero = zero_init_for_ty(self.program, self.types, elem)?;
                                let oob_tmp = self.next_tmp("oob_elem");
                                let _ = writeln!(out, "{indent}{elem_c} {oob_tmp} = {elem_zero};");
                                let _ = writeln!(out, "{indent}(void){oob_tmp};");
                                expr = oob_tmp;
                            } else {
                                expr = format!("({expr}.data[{idx_var}])");
                            }
                            ty = (**elem).clone();
                        }
                        Ty::Named { name, args } if name == "Vec" => {
                            let elem = args
                                .first()
                                .cloned()
                                .ok_or_else(|| "Vec missing element type".to_string())?;
                            let c_elem = c_ty_str(self.types, &elem)?;
                            if is_mut {
                                let ptr_var = self.next_tmp("vec_mut");
                                let _ = writeln!(
                                    out,
                                    "{indent}{c_elem} *{ptr_var} = ({c_elem} *)faro_vec_get_mut(&({expr}), {idx_var}, {file_lit}, {offset}u);"
                                );
                                expr = format!("(*{ptr_var})");
                            } else {
                                expr = format!(
                                    "(*(const {c_elem} *)faro_vec_get({expr}, {idx_var}, {file_lit}, {offset}u))"
                                );
                            }
                            ty = elem;
                        }
                        Ty::Named { name, .. } if name == "Bytes" => {
                            if is_mut {
                                let ptr_var = self.next_tmp("bytes_mut");
                                let _ = writeln!(
                                    out,
                                    "{indent}uint8_t *{ptr_var} = (uint8_t *)faro_vec_get_mut(&({expr}), {idx_var}, {file_lit}, {offset}u);"
                                );
                                expr = format!("(*{ptr_var})");
                            } else {
                                expr = format!(
                                    "(*(const uint8_t *)faro_vec_get({expr}, {idx_var}, {file_lit}, {offset}u))"
                                );
                            }
                            ty = Ty::Prim(PrimTy::U8);
                        }
                        Ty::Named { name, args }
                            if matches!(name.as_str(), "Slice" | "StaticSlice") =>
                        {
                            let elem = args
                                .first()
                                .cloned()
                                .ok_or_else(|| format!("{name} missing element type"))?;
                            let c_elem = c_ty_str(self.types, &elem)?;
                            let _ = writeln!(
                                out,
                                "{indent}faro_slice_bounds_check({idx_var}, {expr}.len, {file_lit}, {offset}u);"
                            );
                            expr = format!("(((const {c_elem} *)({expr}.ptr))[{idx_var}])");
                            ty = elem;
                        }
                        Ty::Named { name, args } if name == "MutSlice" => {
                            let elem = args
                                .first()
                                .cloned()
                                .ok_or_else(|| "MutSlice missing element type".to_string())?;
                            let c_elem = c_ty_str(self.types, &elem)?;
                            let _ = writeln!(
                                out,
                                "{indent}faro_slice_bounds_check({idx_var}, {expr}.len, {file_lit}, {offset}u);"
                            );
                            expr = format!("((({c_elem} *)(uintptr_t)({expr}.ptr))[{idx_var}])");
                            ty = elem;
                        }
                        Ty::Prim(PrimTy::String | PrimTy::Str | PrimTy::StaticStr) | Ty::StrLit => {
                            let _ = writeln!(
                                out,
                                "{indent}faro_slice_bounds_check({idx_var}, {expr}.len, {file_lit}, {offset}u);"
                            );
                            expr = format!("((uint8_t)({expr}.data[{idx_var}]))");
                            ty = Ty::Prim(PrimTy::U8);
                        }
                        Ty::Named { name, .. } if matches!(name.as_str(), "String" | "str") => {
                            let _ = writeln!(
                                out,
                                "{indent}faro_slice_bounds_check({idx_var}, {expr}.len, {file_lit}, {offset}u);"
                            );
                            expr = format!("((uint8_t)({expr}.data[{idx_var}]))");
                            ty = Ty::Prim(PrimTy::U8);
                        }
                        _ => {
                            return Err(format!("cannot index `{}`", ty.display()));
                        }
                    }
                }
            }
        }
        Ok((expr, ty))
    }

    pub(crate) fn lower_operand_expr_cur(
        &mut self,
        op: &Operand,
        expected_ty: Option<&Ty>,
        span: &Span,
        out: &mut String,
        indent: &str,
    ) -> Result<String, String> {
        match op {
            Operand::Copy(place) | Operand::Move(place) => {
                let (expr, ty) = self.lower_place_expr_cur(place, span, out, indent)?;
                if matches!(ty, Ty::Prim(PrimTy::Never)) {
                    if let Some(exp) = expected_ty {
                        let exp_c = c_ty_str(self.types, exp)?;
                        if exp_c != "FaroUnit" {
                            let zero = zero_init_for_ty(self.program, self.types, exp)?;
                            let zero_expr = if zero.starts_with('{') {
                                format!("({exp_c}){zero}")
                            } else {
                                zero
                            };
                            return Ok(format!("((void)({expr}), {zero_expr})"));
                        }
                    }
                }
                Ok(expr)
            }
            Operand::Const(c) => self.emit_const_with_expected(c, expected_ty),
        }
    }

    fn emit_rc_op(
        &mut self,
        op: &RcOp,
        span: &Span,
        out: &mut String,
        indent: &str,
    ) -> Result<(), String> {
        match op {
            RcOp::Dup(local) => {
                let ty = self.local_ty_cur(*local)?;
                if let Some(dup_fn) = self.types.dup_fn_name(&ty) {
                    let lv = self.local_lvalue_cur(*local);
                    let _ = writeln!(out, "{indent}(void){dup_fn}({lv});");
                }
            }
            RcOp::DupPlace(place) => {
                let (expr, ty) = self.lower_place_expr_cur(place, span, out, indent)?;
                if let Some(dup_fn) = self.types.dup_fn_name(&ty) {
                    let _ = writeln!(out, "{indent}(void){dup_fn}({expr});");
                }
            }
            RcOp::Drop(local) => {
                let ty = self.local_ty_cur(*local)?;
                if let Some(drop_fn) = self.types.drop_fn_name(&ty) {
                    let lv = self.local_lvalue_cur(*local);
                    let _ = writeln!(out, "{indent}{drop_fn}({lv});");
                }
            }
            RcOp::DropPlace(place) => {
                let (expr, ty) = self.lower_place_expr_cur_mut(place, span, out, indent)?;
                if let Some(drop_fn) = self.types.drop_fn_name(&ty) {
                    let _ = writeln!(out, "{indent}{drop_fn}({expr});");
                }
            }
            RcOp::ResetReuse { src, dst: _ } => {
                let ty = self.local_ty_cur(*src)?;
                if let Some(drop_fn) = self.types.drop_fn_name(&ty) {
                    let lv = self.local_lvalue_cur(*src);
                    let _ = writeln!(out, "{indent}{drop_fn}({lv});");
                }
            }
            RcOp::DropOld(_) | RcOp::DropOldPlace(_) => {
                // Handled explicitly around the overwriting statement/call.
            }
        }
        Ok(())
    }

    fn emit_edge_drops(
        &self,
        plan: Option<&BlockRcPlan>,
        succ: BlockId,
        edge_err_side: &BTreeSet<LocalId>,
        out: &mut String,
        indent: &str,
    ) -> Result<(), String> {
        let Some(drops) = plan.and_then(|p| p.edge_drops.get(&succ)) else {
            return Ok(());
        };
        for &local in drops {
            let (ty, lv) = if edge_err_side.contains(&local) {
                if let Some(err_ty) = self.type_info.call_dual_err_tys.get(&(self.func.id, local)) {
                    (err_ty.clone(), format!("l_{}_err", local.0))
                } else {
                    (self.local_ty(local)?.clone(), self.local_lvalue(local))
                }
            } else {
                (self.local_ty(local)?.clone(), self.local_lvalue(local))
            };
            if let Some(drop_fn) = self.types.drop_fn_name(&ty) {
                let _ = writeln!(out, "{indent}{drop_fn}({lv});");
            }
        }
        Ok(())
    }

    fn emit_decreases_resets_for_edge(
        &self,
        from_bb: BlockId,
        to_bb: BlockId,
        out: &mut String,
        indent: &str,
    ) {
        for dv in self.decreases_vars.values() {
            if dv.loop_blocks.contains(&from_bb) && !dv.loop_blocks.contains(&to_bb) {
                let _ = writeln!(
                    out,
                    "{indent}faro_dec_has_{}_{} = false;",
                    dv.key_bb.0, dv.index
                );
            }
        }
    }
}

fn compute_decreases_vars(
    program: &MirProgram,
    func: &MirFn,
    type_info: &ProgramTypeInfo,
    contract_mode: ContractMode,
) -> BTreeMap<(BlockId, usize), DecreasesVar> {
    let mut vars = BTreeMap::new();
    if contract_mode != ContractMode::All {
        return vars;
    }

    let n = func.blocks.len();
    let mut preds: Vec<Vec<BlockId>> = vec![Vec::new(); n];
    let mut back_edges: Vec<(BlockId, BlockId)> = Vec::new();
    for bb in &func.blocks {
        let mut succs = Vec::new();
        match &bb.terminator {
            Terminator::Goto(t) => succs.push(*t),
            Terminator::Branch {
                then_bb, else_bb, ..
            } => {
                succs.push(*then_bb);
                succs.push(*else_bb);
            }
            Terminator::Call {
                next_bb,
                unwind_fail_bb,
                ..
            } => {
                succs.push(*next_bb);
                if let Some(u) = unwind_fail_bb {
                    succs.push(*u);
                }
            }
            Terminator::Return(_)
            | Terminator::Fail(_)
            | Terminator::Trap { .. }
            | Terminator::Unreachable => {}
        }
        for succ in succs {
            if succ.0 < n {
                preds[succ.0].push(bb.id);
            }
            if succ.0 <= bb.id.0 {
                back_edges.push((bb.id, succ));
            }
        }
    }

    let mut loops_by_hdr: BTreeMap<BlockId, BTreeSet<BlockId>> = BTreeMap::new();
    for (tail, hdr) in back_edges {
        let blocks = loops_by_hdr.entry(hdr).or_default();
        blocks.insert(hdr);
        let mut queue = VecDeque::new();
        if tail != hdr && blocks.insert(tail) {
            queue.push_back(tail);
        }
        while let Some(b) = queue.pop_front() {
            for &p in &preds[b.0] {
                if blocks.insert(p) {
                    queue.push_back(p);
                }
            }
        }
    }

    let mut decreases_loop = BTreeMap::new();
    for bb in &func.blocks {
        let has_none_hdr = bb.stmts.iter().any(|s| {
            matches!(
                s,
                MirStmt::ContractCheck {
                    kind: ContractKind::LoopDecreases,
                    loop_header: None,
                    ..
                }
            )
        });
        if has_none_hdr {
            if let Some((_, best_blocks)) = loops_by_hdr
                .iter()
                .filter(|(_, blocks)| blocks.contains(&bb.id))
                .min_by_key(|(hdr, blocks)| (blocks.len(), std::cmp::Reverse(hdr.0)))
            {
                decreases_loop.insert(bb.id, best_blocks.clone());
            }
        }
    }

    for bb in &func.blocks {
        for stmt in &bb.stmts {
            if let MirStmt::ContractCheck {
                kind: ContractKind::LoopDecreases,
                index,
                cond,
                loop_header,
                ..
            } = stmt
            {
                let key_bb = loop_header.unwrap_or(bb.id);
                let cond_ty = match cond {
                    Operand::Copy(p) | Operand::Move(p) => {
                        resolve_place_ty_static(program, func, type_info, p)
                            .unwrap_or(Ty::Prim(PrimTy::I64))
                    }
                    Operand::Const(MirConst::Int(_, t)) => t.clone(),
                    _ => Ty::Prim(PrimTy::I64),
                };
                let is_u64 = matches!(
                    normalize_ty(&cond_ty),
                    Ty::Prim(PrimTy::U64 | PrimTy::Usize)
                );
                let loop_blocks = loops_by_hdr
                    .get(&key_bb)
                    .or_else(|| decreases_loop.get(&key_bb))
                    .cloned()
                    .unwrap_or_else(|| BTreeSet::from([key_bb, bb.id]));
                vars.entry((key_bb, *index)).or_insert(DecreasesVar {
                    key_bb,
                    index: *index,
                    is_u64,
                    loop_blocks,
                });
            }
        }
    }

    vars
}

#[allow(clippy::too_many_arguments)]
fn emit_contract_clause_checks(
    ctx: &mut FnEmitCtx<'_, '_>,
    clauses: &[MirContractClause],
    kind_label: &str,
    extra_arg: Option<(&str, &Ty)>,
    pass_old_ctx: bool,
    out: &mut String,
    indent: &str,
) -> Result<(), String> {
    for clause in clauses {
        let eval_fn = ctx
            .program
            .get_fn(clause.eval_fn)
            .ok_or_else(|| format!("missing contract eval fn {}", clause.eval_fn))?;
        let c_eval_fn = ctx
            .fn_names
            .get(&clause.eval_fn)
            .ok_or_else(|| format!("missing mangled name for {}", clause.eval_fn))?
            .clone();
        let mut call_args =
            Vec::with_capacity(ctx.func.params.len() + 1 + usize::from(pass_old_ctx));
        for (idx, p) in ctx.func.params.iter().enumerate() {
            let expects_inout = eval_fn
                .params
                .get(idx)
                .is_some_and(|ep| ep.mode == ParamMode::Inout);
            if expects_inout {
                if p.mode == ParamMode::Inout {
                    call_args.push(format!("p_{}", p.local.0));
                } else {
                    call_args.push(format!("(&p_{})", p.local.0));
                }
            } else {
                call_args.push(ctx.local_lvalue(p.local));
            }
        }
        if let Some((extra_expr, extra_ty)) = extra_arg {
            if let Some(ep) = eval_fn.params.get(ctx.func.params.len()) {
                let extra_c = c_ty_str(ctx.types, extra_ty)?;
                let ep_c = c_ty_str(ctx.types, &ep.ty)?;
                let val_expr = if extra_c == ep_c {
                    extra_expr.to_string()
                } else {
                    coerce_err_expr(ctx, extra_expr, extra_ty, &ep.ty)?
                };
                if ep.mode == ParamMode::Inout {
                    let tmp = ctx.next_tmp("cext");
                    let _ = writeln!(out, "{indent}{ep_c} {tmp} = {val_expr};");
                    call_args.push(format!("(&{tmp})"));
                } else {
                    call_args.push(val_expr);
                }
            }
        }
        if pass_old_ctx {
            call_args.push("(&faro_old_ctx)".to_string());
        }
        if ctx.fn_uses_caps(clause.eval_fn) {
            call_args.push("faro_caps".to_string());
        }
        let msg_lit = c_string_literal(&format!("{kind_label} failed: {}", clause.label));
        let file_lit = c_string_literal(&clause.span.file);
        let offset = clause.span.start as u32;
        let _ = writeln!(
            out,
            "{indent}if (!{c_eval_fn}({})) {{",
            call_args.join(", ")
        );
        let _ = writeln!(
            out,
            "{indent}    faro_trap(\"contract\", {msg_lit}, {file_lit}, {offset}u);"
        );
        let _ = writeln!(out, "{indent}}}");
    }
    Ok(())
}

fn emit_old_ctx_drops(ctx: &FnEmitCtx<'_, '_>, out: &mut String, indent: &str) {
    if !ctx.old_ctx_plan.owners.contains(&ctx.func.id) {
        return;
    }
    for (idx, cap) in ctx.func.old_captures.iter().enumerate() {
        if let Some(cap_fn) = ctx.program.get_fn(cap.eval_fn) {
            if let Some(drop_fn) = ctx.types.drop_fn_name(&cap_fn.ret_ty) {
                let _ = writeln!(out, "{indent}{drop_fn}(faro_old_ctx.s_{idx});");
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_fn_def<'a>(
    program: &'a MirProgram,
    func: &'a MirFn,
    contract_mode: ContractMode,
    freestanding: bool,
    old_ctx_plan: &'a OldCtxPlan,
    cap_analysis: &'a CapAnalysis,
    dynamic_ops: &'a BTreeMap<String, Vec<DynamicVtableOp>>,
    type_info: &'a ProgramTypeInfo,
    types: &'a CTypeRegistry,
    rc_plan: Option<&FnRcPlan>,
    closure_wrappers: &'a ClosureWrapperPlan,
    fn_names: &'a BTreeMap<MirFnId, String>,
    helpers: &mut HelperEmitter<'a>,
    out: &mut String,
) -> Result<(), String> {
    let emit_cap_ctx = !cap_analysis.caps.is_empty();
    let uses_caps = emit_cap_ctx && cap_analysis.cap_using_fns.contains(&func.id);
    let is_ext_abi = fn_has_external_c_abi(func);
    let takes_caps_param = uses_caps && !is_ext_abi;
    let fn_old_owner = old_ctx_plan.fn_old_owner.get(&func.id).copied();
    let sig = format_fn_signature(
        func,
        fn_old_owner,
        takes_caps_param,
        type_info,
        types,
        fn_names,
    )?;
    let prefix = format_fn_attr_prefix(func);
    let _ = writeln!(out, "{prefix}{sig} {{");

    let mut param_map = BTreeMap::new();
    for p in &func.params {
        param_map.insert(p.local, p);
        let _ = writeln!(out, "    (void)p_{};", p.local.0);
    }
    if fn_old_owner.is_some() {
        out.push_str("    (void)faro_old_ctx;\n");
    }
    if uses_caps {
        if is_ext_abi {
            out.push_str("    FaroCapCtx faro_local_caps = {0};\n");
            out.push_str("    FaroCapCtx *faro_caps = &faro_local_caps;\n");
        }
        out.push_str("    (void)faro_caps;\n");
    }

    let cap_stack_plan = analyze_fn_cap_stacks(program, func, type_info);
    for cap_name in &cap_stack_plan.pushed_caps {
        if cap_analysis.caps.contains_key(cap_name) {
            let cap_c = mangle_ident(cap_name);
            let _ = writeln!(
                out,
                "    FaroCapFrame_{cap_c} *faro_saved_cap_{cap_c} = faro_caps->cap_{cap_c};"
            );
            let _ = writeln!(out, "    (void)faro_saved_cap_{cap_c};");
        }
    }
    for push in &cap_stack_plan.pushes {
        let k = push.index;
        if cap_analysis.caps.contains_key(&push.cap_name) {
            let cap_c = mangle_ident(&push.cap_name);
            let _ = writeln!(out, "    FaroCapFrame_{cap_c} faro_cap_frame_{k} = {{0}};");
            let _ = writeln!(out, "    (void)faro_cap_frame_{k};");
        }
        let _ = writeln!(out, "    bool faro_cap_active_{k} = false;");
        let _ = writeln!(out, "    (void)faro_cap_active_{k};");
        if !push.is_inout {
            let val_c = c_ty_str(types, &push.val_ty)?;
            let zero = zero_init_for_ty(program, types, &push.val_ty)?;
            let _ = writeln!(out, "    {val_c} faro_cap_val_{k} = {zero};");
            let _ = writeln!(out, "    (void)faro_cap_val_{k};");
        }
    }
    if cap_stack_plan.needs_runtime_stack {
        let n = cap_stack_plan.pushes.len();
        let _ = writeln!(out, "    int faro_cap_stk[{n}] = {{0}};");
        out.push_str("    size_t faro_cap_sp = 0u;\n");
        out.push_str("    (void)faro_cap_stk;\n    (void)faro_cap_sp;\n");
    }

    let narrow_at_block_entry = compute_narrowing(func);
    let eu_checked_locals = collect_eu_checked_locals(func, type_info, &narrow_at_block_entry);

    for local in &func.locals {
        if !param_map.contains_key(&local.id) {
            let eff_ty = type_info.effective_local_ty(func, local.id);
            let c_ty = c_ty_str(types, eff_ty)?;
            let zero = zero_init_for_ty(program, types, eff_ty)?;
            let _ = writeln!(out, "    {c_ty} l_{} = {zero};", local.id.0);
            let _ = writeln!(out, "    (void)l_{};", local.id.0);
        }
        if let Some(err_ty) = type_info.call_dual_err_tys.get(&(func.id, local.id)) {
            let err_c = c_ty_str(types, err_ty)?;
            let err_zero = zero_init_for_ty(program, types, err_ty)?;
            let _ = writeln!(out, "    {err_c} l_{}_err = {err_zero};", local.id.0);
            let _ = writeln!(out, "    (void)l_{}_err;", local.id.0);
        }
        if eu_checked_locals.contains(&local.id) {
            let _ = writeln!(out, "    bool l_{}_eu_ok = false;", local.id.0);
            let _ = writeln!(out, "    (void)l_{}_eu_ok;", local.id.0);
        }
    }

    let decreases_vars = compute_decreases_vars(program, func, type_info, contract_mode);
    for dv in decreases_vars.values() {
        let prev_c = if dv.is_u64 { "uint64_t" } else { "int64_t" };
        let _ = writeln!(
            out,
            "    bool faro_dec_has_{}_{} = false;",
            dv.key_bb.0, dv.index
        );
        let _ = writeln!(
            out,
            "    {prev_c} faro_dec_prev_{}_{} = 0;",
            dv.key_bb.0, dv.index
        );
        let _ = writeln!(out, "    (void)faro_dec_has_{}_{};", dv.key_bb.0, dv.index);
        let _ = writeln!(out, "    (void)faro_dec_prev_{}_{};", dv.key_bb.0, dv.index);
    }

    let is_old_owner = old_ctx_plan.owners.contains(&func.id);
    if is_old_owner {
        let _ = writeln!(out, "    FaroOld_{} faro_old_ctx = {{0}};", func.id.0);
        out.push_str("    (void)faro_old_ctx;\n");
    }

    if !func.locals.is_empty()
        || !decreases_vars.is_empty()
        || is_old_owner
        || !cap_stack_plan.pushes.is_empty()
    {
        out.push('\n');
    }

    let jump_targets = collect_jump_targets(func);
    let error_side_at_block_entry = compute_error_side_locals(func, type_info);
    let (static_aliases_at_block_entry, const_strs_at_block_entry) =
        compute_static_and_str_aliases(func);

    let mut ctx = FnEmitCtx {
        program,
        func,
        freestanding,
        contract_mode,
        old_ctx_plan,
        cap_analysis,
        dynamic_ops,
        cap_stack_plan,
        type_info,
        types,
        closure_wrappers,
        fn_names,
        helpers,
        param_map,
        narrow_at_block_entry,
        error_side_at_block_entry,
        cur_error_side: BTreeSet::new(),
        static_aliases_at_block_entry,
        cur_static_aliases: BTreeMap::new(),
        const_strs_at_block_entry,
        cur_const_strs: BTreeMap::new(),
        eu_checked_locals,
        slice_bufs: Vec::new(),
        decreases_vars,
        cur_bb: BlockId(0),
        tmp_seq: 0,
    };

    let mut entry_checks_out = String::new();
    if should_check_requires(func, contract_mode) && !func.requires.is_empty() {
        emit_contract_clause_checks(
            &mut ctx,
            &func.requires,
            "require",
            None,
            false,
            &mut entry_checks_out,
            "    ",
        )?;
    }
    if is_old_owner {
        for (idx, cap) in func.old_captures.iter().enumerate() {
            let cap_fn = program
                .get_fn(cap.eval_fn)
                .ok_or_else(|| format!("missing old capture fn {}", cap.eval_fn))?;
            let c_cap_fn = fn_names
                .get(&cap.eval_fn)
                .ok_or_else(|| format!("missing mangled name for {}", cap.eval_fn))?;
            let mut cap_args = Vec::with_capacity(func.params.len() + 1);
            for (p_idx, p) in func.params.iter().enumerate() {
                let expects_inout = cap_fn
                    .params
                    .get(p_idx)
                    .is_some_and(|ep| ep.mode == ParamMode::Inout);
                if expects_inout {
                    if p.mode == ParamMode::Inout {
                        cap_args.push(format!("p_{}", p.local.0));
                    } else {
                        cap_args.push(format!("(&p_{})", p.local.0));
                    }
                } else {
                    cap_args.push(ctx.local_lvalue(p.local));
                }
            }
            if ctx.fn_uses_caps(cap.eval_fn) {
                cap_args.push("faro_caps".to_string());
            }
            let _ = writeln!(
                entry_checks_out,
                "    faro_old_ctx.s_{idx} = {c_cap_fn}({});",
                cap_args.join(", ")
            );
        }
    }

    let mut body_out = String::new();
    for bb in &func.blocks {
        ctx.cur_bb = bb.id;
        if jump_targets.contains(&bb.id) {
            let _ = writeln!(body_out, "bb{}: {{", bb.id.0);
        } else {
            body_out.push_str("    {\n");
        }

        let block_plan = rc_plan.and_then(|p| p.blocks.get(&bb.id));
        let mut narrow_state = ctx
            .narrow_at_block_entry
            .get(&bb.id)
            .cloned()
            .unwrap_or_default();
        ctx.cur_error_side = ctx
            .error_side_at_block_entry
            .get(&bb.id)
            .cloned()
            .unwrap_or_default();
        ctx.cur_static_aliases = ctx
            .static_aliases_at_block_entry
            .get(&bb.id)
            .cloned()
            .unwrap_or_default();
        ctx.cur_const_strs = ctx
            .const_strs_at_block_entry
            .get(&bb.id)
            .cloned()
            .unwrap_or_default();

        for (stmt_idx, stmt) in bb.stmts.iter().enumerate() {
            if let Some(before_ops) = block_plan.and_then(|p| p.before_stmt.get(&stmt_idx)) {
                for op in before_ops {
                    ctx.emit_rc_op(op, &func.span, &mut body_out, "    ")?;
                }
            }

            let after_ops = block_plan.and_then(|p| p.after_stmt.get(&stmt_idx));
            emit_stmt(
                &mut ctx,
                stmt_idx,
                stmt,
                after_ops,
                &mut narrow_state,
                &mut body_out,
            )?;
        }

        emit_terminator(&mut ctx, &bb.terminator, block_plan, &mut body_out)?;
        body_out.push_str("    }\n");
    }

    for (buf_name, elem_ty, len, needs_drop) in &ctx.slice_bufs {
        let elem_c = c_ty_str(types, elem_ty)?;
        let _ = writeln!(out, "    {elem_c} {buf_name}[{len}] = {{0}};");
        let _ = writeln!(out, "    (void){buf_name};");
        if *needs_drop {
            let _ = writeln!(out, "    bool {buf_name}_init = false;");
            let _ = writeln!(out, "    (void){buf_name}_init;");
        }
    }
    if !ctx.slice_bufs.is_empty() {
        out.push('\n');
    }
    if !entry_checks_out.is_empty() {
        out.push_str(&entry_checks_out);
        out.push('\n');
    }
    out.push_str(&body_out);

    out.push_str("}\n\n");
    Ok(())
}

fn collect_jump_targets(func: &MirFn) -> BTreeSet<BlockId> {
    let mut targets = BTreeSet::new();
    for bb in &func.blocks {
        match &bb.terminator {
            Terminator::Goto(t) => {
                targets.insert(*t);
            }
            Terminator::Branch {
                then_bb, else_bb, ..
            } => {
                targets.insert(*then_bb);
                targets.insert(*else_bb);
            }
            Terminator::Call {
                next_bb,
                unwind_fail_bb,
                ..
            } => {
                targets.insert(*next_bb);
                if let Some(u) = unwind_fail_bb {
                    targets.insert(*u);
                }
            }
            Terminator::Return(_)
            | Terminator::Fail(_)
            | Terminator::Trap { .. }
            | Terminator::Unreachable => {}
        }
    }
    targets
}

fn compute_narrowing(func: &MirFn) -> BTreeMap<BlockId, BTreeMap<String, NarrowFact>> {
    let n = func.blocks.len();
    let mut in_facts: Vec<Option<BTreeMap<String, NarrowFact>>> = vec![None; n];
    if n > 0 {
        in_facts[0] = Some(BTreeMap::new());
    }

    let mut queue = VecDeque::new();
    if n > 0 {
        queue.push_back(0usize);
    }

    while let Some(bb_idx) = queue.pop_front() {
        let Some(mut facts) = in_facts[bb_idx].clone() else {
            continue;
        };
        let bb = &func.blocks[bb_idx];
        let mut last_match_tests: BTreeMap<LocalId, (String, MatchTestKind)> = BTreeMap::new();

        for stmt in &bb.stmts {
            match stmt {
                MirStmt::Assign(dst, Rvalue::MatchTest { scrutinee, test }) => {
                    invalidate_narrowing_for_place(&mut facts, dst);
                    invalidate_last_match_tests(&mut last_match_tests, dst.local);
                    if dst.projections.is_empty() {
                        if let Operand::Copy(sp) | Operand::Move(sp) = scrutinee {
                            last_match_tests.insert(dst.local, (sp.to_string(), test.clone()));
                        }
                    }
                }
                MirStmt::Assign(dst, _) => {
                    invalidate_narrowing_for_place(&mut facts, dst);
                    invalidate_last_match_tests(&mut last_match_tests, dst.local);
                }
                _ => {}
            }
        }

        let mut edges: Vec<(BlockId, BTreeMap<String, NarrowFact>)> = Vec::new();
        match &bb.terminator {
            Terminator::Goto(t) => edges.push((*t, facts)),
            Terminator::Branch {
                cond,
                then_bb,
                else_bb,
            } => {
                let mut then_facts = facts.clone();
                let mut else_facts = facts;
                if let Operand::Copy(cp) | Operand::Move(cp) = cond {
                    if cp.projections.is_empty() {
                        if let Some((scrut_key, test)) = last_match_tests.get(&cp.local) {
                            match test {
                                MatchTestKind::EnumVariant { variant, .. } => {
                                    then_facts.insert(
                                        scrut_key.clone(),
                                        NarrowFact::EnumVariant(variant.clone()),
                                    );
                                }
                                MatchTestKind::IsOk => {
                                    then_facts
                                        .insert(scrut_key.clone(), NarrowFact::ResultSide(true));
                                    else_facts
                                        .insert(scrut_key.clone(), NarrowFact::ResultSide(false));
                                }
                                MatchTestKind::IsErr => {
                                    then_facts
                                        .insert(scrut_key.clone(), NarrowFact::ResultSide(false));
                                    else_facts
                                        .insert(scrut_key.clone(), NarrowFact::ResultSide(true));
                                }
                                _ => {}
                            }
                        }
                    }
                }
                edges.push((*then_bb, then_facts));
                edges.push((*else_bb, else_facts));
            }
            Terminator::Call {
                dst,
                next_bb,
                unwind_fail_bb,
                ..
            } => {
                invalidate_narrowing_for_place(&mut facts, dst);
                edges.push((*next_bb, facts.clone()));
                if let Some(u) = unwind_fail_bb {
                    edges.push((*u, facts));
                }
            }
            Terminator::Return(_)
            | Terminator::Fail(_)
            | Terminator::Trap { .. }
            | Terminator::Unreachable => {}
        }

        for (succ, edge_facts) in edges {
            if succ.0 >= n {
                continue;
            }
            match &mut in_facts[succ.0] {
                None => {
                    in_facts[succ.0] = Some(edge_facts);
                    queue.push_back(succ.0);
                }
                Some(existing) => {
                    let prev_len = existing.len();
                    existing.retain(|k, v| edge_facts.get(k) == Some(v));
                    if existing.len() != prev_len {
                        queue.push_back(succ.0);
                    }
                }
            }
        }
    }

    in_facts
        .into_iter()
        .enumerate()
        .filter_map(|(i, f)| f.map(|m| (BlockId(i), m)))
        .collect()
}

fn place_key_matches_local(key: &str, local: LocalId) -> bool {
    let prefix_dot = format!("{local}.");
    let prefix_brack = format!("{local}[");
    let exact = local.to_string();
    key == exact || key.starts_with(&prefix_dot) || key.starts_with(&prefix_brack)
}

fn invalidate_narrowing_for_place(facts: &mut BTreeMap<String, NarrowFact>, place: &Place) {
    facts.retain(|k, _| !place_key_matches_local(k, place.local));
}

fn invalidate_last_match_tests(
    last_match_tests: &mut BTreeMap<LocalId, (String, MatchTestKind)>,
    local: LocalId,
) {
    last_match_tests.remove(&local);
    last_match_tests.retain(|_, (scrut_key, _)| !place_key_matches_local(scrut_key, local));
}

fn collect_eu_checked_locals(
    func: &MirFn,
    type_info: &ProgramTypeInfo,
    narrow_at_block_entry: &BTreeMap<BlockId, BTreeMap<String, NarrowFact>>,
) -> BTreeSet<LocalId> {
    let mut out = BTreeSet::new();
    for bb in &func.blocks {
        let mut narrow_state = narrow_at_block_entry
            .get(&bb.id)
            .cloned()
            .unwrap_or_default();
        for stmt in &bb.stmts {
            if let MirStmt::Assign(
                dst,
                Rvalue::ExtractField {
                    base: Operand::Copy(src) | Operand::Move(src),
                    index: 0,
                },
            ) = stmt
            {
                if dst.projections.is_empty()
                    && src.projections.is_empty()
                    && narrow_state.get(&src.to_string()) != Some(&NarrowFact::ResultSide(true))
                {
                    let base_ty = type_info.effective_local_ty(func, src.local);
                    let dst_ty = type_info.effective_local_ty(func, dst.local);
                    if let (
                        Ty::Named { name, args },
                        Ty::Named {
                            name: dst_enum_name,
                            ..
                        },
                    ) = (base_ty, dst_ty)
                    {
                        if name == "Result" {
                            if let Some(Ty::ErrorUnion(errs)) = args.get(1) {
                                if errs.contains(dst_enum_name) {
                                    out.insert(dst.local);
                                }
                            }
                        }
                    }
                }
            }
            if let MirStmt::Assign(dst, _) = stmt {
                invalidate_narrowing_for_place(&mut narrow_state, dst);
            }
        }
    }
    out
}

fn compute_error_side_locals(
    func: &MirFn,
    type_info: &ProgramTypeInfo,
) -> BTreeMap<BlockId, BTreeSet<LocalId>> {
    let n = func.blocks.len();
    let mut in_sets: Vec<Option<BTreeSet<LocalId>>> = vec![None; n];
    if n > 0 {
        in_sets[0] = Some(BTreeSet::new());
    }
    let mut queue = VecDeque::new();
    if n > 0 {
        queue.push_back(0usize);
    }
    while let Some(bb_idx) = queue.pop_front() {
        let Some(mut cur) = in_sets[bb_idx].clone() else {
            continue;
        };
        let bb = &func.blocks[bb_idx];
        for stmt in &bb.stmts {
            if let MirStmt::Assign(dst, _) = stmt {
                if dst.projections.is_empty() {
                    cur.remove(&dst.local);
                }
            }
        }
        let mut edges = Vec::new();
        match &bb.terminator {
            Terminator::Goto(t) => edges.push((*t, cur)),
            Terminator::Branch {
                then_bb, else_bb, ..
            } => {
                edges.push((*then_bb, cur.clone()));
                edges.push((*else_bb, cur));
            }
            Terminator::Call {
                dst,
                next_bb,
                unwind_fail_bb,
                ..
            } => {
                let mut next_set = cur.clone();
                if dst.projections.is_empty() {
                    next_set.remove(&dst.local);
                }
                edges.push((*next_bb, next_set));
                if let Some(fb) = unwind_fail_bb {
                    let mut fail_set = cur;
                    if dst.projections.is_empty()
                        && type_info
                            .call_dual_err_tys
                            .contains_key(&(func.id, dst.local))
                    {
                        fail_set.insert(dst.local);
                    }
                    edges.push((*fb, fail_set));
                }
            }
            _ => {}
        }
        for (succ, edge_set) in edges {
            if succ.0 >= n {
                continue;
            }
            match &mut in_sets[succ.0] {
                None => {
                    in_sets[succ.0] = Some(edge_set);
                    queue.push_back(succ.0);
                }
                Some(existing) => {
                    let prev_len = existing.len();
                    existing.retain(|l| edge_set.contains(l));
                    if existing.len() != prev_len {
                        queue.push_back(succ.0);
                    }
                }
            }
        }
    }
    in_sets
        .into_iter()
        .enumerate()
        .filter_map(|(i, s)| s.map(|set| (BlockId(i), set)))
        .collect()
}

fn update_alias_maps_for_stmt(
    stmt: &MirStmt,
    static_aliases: &mut BTreeMap<LocalId, String>,
    const_strs: &mut BTreeMap<LocalId, String>,
) {
    if let MirStmt::Assign(dst, rv) = stmt {
        if dst.projections.is_empty() {
            static_aliases.remove(&dst.local);
            const_strs.remove(&dst.local);
            match rv {
                Rvalue::ReadStatic(name) => {
                    static_aliases.insert(dst.local, name.clone());
                }
                Rvalue::Use(Operand::Const(MirConst::Str(s))) => {
                    const_strs.insert(dst.local, s.clone());
                }
                Rvalue::Use(Operand::Copy(src) | Operand::Move(src))
                    if src.projections.is_empty() =>
                {
                    if let Some(st) = static_aliases.get(&src.local).cloned() {
                        static_aliases.insert(dst.local, st);
                    }
                    if let Some(s) = const_strs.get(&src.local).cloned() {
                        const_strs.insert(dst.local, s);
                    }
                }
                _ => {}
            }
        }
    }
}

type BlockAliasMap = BTreeMap<BlockId, BTreeMap<LocalId, String>>;

fn compute_static_and_str_aliases(func: &MirFn) -> (BlockAliasMap, BlockAliasMap) {
    let n = func.blocks.len();
    let mut in_static: Vec<Option<BTreeMap<LocalId, String>>> = vec![None; n];
    let mut in_str: Vec<Option<BTreeMap<LocalId, String>>> = vec![None; n];
    if n > 0 {
        in_static[0] = Some(BTreeMap::new());
        in_str[0] = Some(BTreeMap::new());
    }
    let mut queue = VecDeque::new();
    if n > 0 {
        queue.push_back(0usize);
    }
    while let Some(bb_idx) = queue.pop_front() {
        let (Some(mut st_map), Some(mut str_map)) =
            (in_static[bb_idx].clone(), in_str[bb_idx].clone())
        else {
            continue;
        };
        let bb = &func.blocks[bb_idx];
        for stmt in &bb.stmts {
            update_alias_maps_for_stmt(stmt, &mut st_map, &mut str_map);
        }
        let mut succs = Vec::new();
        match &bb.terminator {
            Terminator::Goto(t) => succs.push(*t),
            Terminator::Branch {
                then_bb, else_bb, ..
            } => {
                succs.push(*then_bb);
                succs.push(*else_bb);
            }
            Terminator::Call {
                dst,
                next_bb,
                unwind_fail_bb,
                ..
            } => {
                if dst.projections.is_empty() {
                    st_map.remove(&dst.local);
                    str_map.remove(&dst.local);
                }
                succs.push(*next_bb);
                if let Some(fb) = unwind_fail_bb {
                    succs.push(*fb);
                }
            }
            Terminator::Return(_)
            | Terminator::Fail(_)
            | Terminator::Trap { .. }
            | Terminator::Unreachable => {}
        }
        for succ in succs {
            if succ.0 >= n {
                continue;
            }
            let mut changed = false;
            match &mut in_static[succ.0] {
                None => {
                    in_static[succ.0] = Some(st_map.clone());
                    changed = true;
                }
                Some(existing) => {
                    let prev = existing.len();
                    existing.retain(|k, v| st_map.get(k) == Some(v));
                    if existing.len() != prev {
                        changed = true;
                    }
                }
            }
            match &mut in_str[succ.0] {
                None => {
                    in_str[succ.0] = Some(str_map.clone());
                    changed = true;
                }
                Some(existing) => {
                    let prev = existing.len();
                    existing.retain(|k, v| str_map.get(k) == Some(v));
                    if existing.len() != prev {
                        changed = true;
                    }
                }
            }
            if changed {
                queue.push_back(succ.0);
            }
        }
    }
    let st_out = in_static
        .into_iter()
        .enumerate()
        .filter_map(|(i, m)| m.map(|map| (BlockId(i), map)))
        .collect();
    let str_out = in_str
        .into_iter()
        .enumerate()
        .filter_map(|(i, m)| m.map(|map| (BlockId(i), map)))
        .collect();
    (st_out, str_out)
}

pub(crate) fn coerce_err_expr_with_helpers(
    program: &MirProgram,
    types: &CTypeRegistry,
    helpers: &mut HelperEmitter<'_>,
    fn_name: &str,
    expr: &str,
    src_ty: &Ty,
    dst_err_ty: &Ty,
) -> Result<String, String> {
    let src_c = c_ty_str(types, src_ty)?;
    let dst_c = c_ty_str(types, dst_err_ty)?;
    if src_c == dst_c {
        return Ok(expr.to_string());
    }
    if *src_ty == Ty::Prim(PrimTy::Unit) {
        let zero = zero_init_for_ty(program, types, dst_err_ty)?;
        let cast_zero = if zero.starts_with('{') {
            format!("({dst_c}){zero}")
        } else {
            format!("({dst_c})({zero})")
        };
        return Ok(format!("((void)({expr}), {cast_zero})"));
    }
    if let Ty::ErrorUnion(dst_errs) = dst_err_ty {
        match src_ty {
            Ty::Named { name, .. } if dst_errs.contains(name) => {
                let e_tag = mangle_ident(name);
                let e_field = mangle_field_name(name);
                return Ok(format!(
                    "(({dst_c}){{ .tag = {dst_c}_TAG_{e_tag}, .u = {{ .{e_field} = {expr} }} }})"
                ));
            }
            Ty::ErrorUnion(src_errs) => {
                let helper = helpers.ensure_eu_widen_helper(src_ty, dst_err_ty, src_errs)?;
                return Ok(format!("{helper}({expr})"));
            }
            _ => {}
        }
    }
    Err(format!(
        "cannot convert error type `{}` to `{}` in `{fn_name}`",
        src_ty.display(),
        dst_err_ty.display(),
    ))
}

fn coerce_err_expr(
    ctx: &mut FnEmitCtx<'_, '_>,
    expr: &str,
    src_ty: &Ty,
    dst_err_ty: &Ty,
) -> Result<String, String> {
    coerce_err_expr_with_helpers(
        ctx.program,
        ctx.types,
        ctx.helpers,
        &ctx.func.name,
        expr,
        src_ty,
        dst_err_ty,
    )
}

fn has_any_discard_fn(program: &MirProgram, ty: &Ty, seen: &mut BTreeSet<String>) -> bool {
    match ty {
        Ty::Tuple(elems) => elems.iter().any(|e| has_any_discard_fn(program, e, seen)),
        Ty::Array(elem, len) => *len > 0 && has_any_discard_fn(program, elem, seen),
        Ty::Named { name, args } => match name.as_str() {
            "Option" => args
                .first()
                .is_some_and(|t| has_any_discard_fn(program, t, seen)),
            "Result" => args.iter().any(|t| has_any_discard_fn(program, t, seen)),
            _ => {
                if !seen.insert(name.clone()) {
                    return false;
                }
                if let Some(sdef) = program.structs.get(name) {
                    if sdef.discard_fn.is_some() {
                        return true;
                    }
                    return sdef
                        .fields
                        .iter()
                        .any(|(_, fty)| has_any_discard_fn(program, fty, seen));
                }
                if let Some(payloads) = program.enum_payloads.get(name) {
                    return payloads.values().any(|ptys| {
                        ptys.iter()
                            .any(|pty| has_any_discard_fn(program, pty, seen))
                    });
                }
                false
            }
        },
        _ => false,
    }
}

fn emit_discard_unique_val(
    ctx: &mut FnEmitCtx<'_, '_>,
    ty: &Ty,
    expr: &str,
    is_lvalue: bool,
    out: &mut String,
    indent: &str,
) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    if !has_any_discard_fn(ctx.program, ty, &mut seen) {
        if let Some(drop_fn) = ctx.types.drop_fn_name(ty) {
            let _ = writeln!(out, "{indent}{drop_fn}({expr});");
        }
        if is_lvalue {
            let c_ty = c_ty_str(ctx.types, ty)?;
            let zero = zero_init_for_ty(ctx.program, ctx.types, ty)?;
            let _ = writeln!(out, "{indent}{expr} = ({c_ty}){zero};");
        }
        return Ok(());
    }

    match ty {
        Ty::Named { name, .. } if ctx.program.structs.contains_key(name) => {
            let sdef = ctx.program.structs[name].clone();
            if let Some(discard_id) = sdef.discard_fn {
                let discard_fn = ctx
                    .program
                    .get_fn(discard_id)
                    .ok_or_else(|| format!("missing discard fn {discard_id}"))?;
                let c_discard = ctx
                    .fn_names
                    .get(&discard_id)
                    .ok_or_else(|| format!("missing mangled name for discard {discard_id}"))?
                    .clone();
                let is_inout = discard_fn
                    .params
                    .first()
                    .is_some_and(|p| p.mode == ParamMode::Inout);
                let cap_arg = if ctx.fn_uses_caps(discard_id) {
                    ", faro_caps"
                } else {
                    ""
                };
                if is_inout {
                    if is_lvalue {
                        let _ = writeln!(out, "{indent}(void){c_discard}(&({expr}){cap_arg});");
                    } else {
                        let c_ty = c_ty_str(ctx.types, ty)?;
                        let tmp = ctx.next_tmp("disc");
                        let _ = writeln!(out, "{indent}{c_ty} {tmp} = {expr};");
                        let _ = writeln!(out, "{indent}(void){c_discard}(&{tmp}{cap_arg});");
                    }
                } else {
                    let _ = writeln!(out, "{indent}(void){c_discard}({expr}{cap_arg});");
                }
            } else {
                for (fname, fty) in sdef.fields.iter().rev() {
                    let cf = mangle_field_name(fname);
                    let fexpr = format!("({expr}.{cf})");
                    emit_discard_unique_val(ctx, fty, &fexpr, false, out, indent)?;
                }
            }
        }
        Ty::Tuple(elems) => {
            for (idx, ety) in elems.iter().enumerate().rev() {
                let fexpr = format!("({expr}.f{idx})");
                emit_discard_unique_val(ctx, ety, &fexpr, false, out, indent)?;
            }
        }
        Ty::Array(elem, len) => {
            if *len > 0 {
                let idx_var = ctx.next_tmp("disc_i");
                let _ = writeln!(
                    out,
                    "{indent}for (size_t {idx_var} = {len}u; {idx_var} > 0u; {idx_var} -= 1u) {{"
                );
                let elem_expr = format!("({expr}.data[{idx_var} - 1u])");
                emit_discard_unique_val(
                    ctx,
                    elem,
                    &elem_expr,
                    false,
                    out,
                    &format!("{indent}    "),
                )?;
                let _ = writeln!(out, "{indent}}}");
            }
        }
        Ty::Named { name, args } if name == "Option" => {
            if let Some(inner) = args.first() {
                let _ = writeln!(out, "{indent}if ({expr}.is_some) {{");
                let inner_expr = format!("({expr}.value)");
                emit_discard_unique_val(
                    ctx,
                    inner,
                    &inner_expr,
                    false,
                    out,
                    &format!("{indent}    "),
                )?;
                let _ = writeln!(out, "{indent}}}");
            }
        }
        Ty::Named { name, args } if name == "Result" => {
            if let (Some(ok), Some(err)) = (args.first(), args.get(1)) {
                let _ = writeln!(out, "{indent}if ({expr}.is_ok) {{");
                let ok_expr = format!("({expr}.u.ok)");
                emit_discard_unique_val(ctx, ok, &ok_expr, false, out, &format!("{indent}    "))?;
                let _ = writeln!(out, "{indent}}} else {{");
                let err_expr = format!("({expr}.u.err)");
                emit_discard_unique_val(ctx, err, &err_expr, false, out, &format!("{indent}    "))?;
                let _ = writeln!(out, "{indent}}}");
            }
        }
        Ty::Named { name, .. } if ctx.program.enums.contains_key(name) => {
            let variants = ctx.program.enums[name].clone();
            let payloads = ctx
                .program
                .enum_payloads
                .get(name)
                .cloned()
                .unwrap_or_default();
            let c_ty = c_ty_str(ctx.types, ty)?;
            let _ = writeln!(out, "{indent}switch ({expr}.tag) {{");
            for var in &variants {
                let Some(ptys) = payloads.get(var) else {
                    continue;
                };
                if ptys.is_empty() {
                    continue;
                }
                let v_tag = mangle_ident(var);
                let v_field = mangle_field_name(var);
                let _ = writeln!(out, "{indent}    case {c_ty}_TAG_{v_tag}:");
                for (i, pty) in ptys.iter().enumerate().rev() {
                    let pexpr = format!("({expr}.u.{v_field}.f{i})");
                    emit_discard_unique_val(
                        ctx,
                        pty,
                        &pexpr,
                        false,
                        out,
                        &format!("{indent}        "),
                    )?;
                }
                let _ = writeln!(out, "{indent}        break;");
            }
            let _ = writeln!(
                out,
                "{indent}    default:\n{indent}        break;\n{indent}}}"
            );
        }
        _ => {}
    }

    if is_lvalue {
        let c_ty = c_ty_str(ctx.types, ty)?;
        let zero = zero_init_for_ty(ctx.program, ctx.types, ty)?;
        let _ = writeln!(out, "{indent}{expr} = ({c_ty}){zero};");
    }
    Ok(())
}

fn emit_cap_pop_for_idx(
    ctx: &FnEmitCtx<'_, '_>,
    k: usize,
    out: &mut String,
    indent: &str,
) -> Result<(), String> {
    let push = &ctx.cap_stack_plan.pushes[k];
    let _ = writeln!(out, "{indent}if (faro_cap_active_{k}) {{");
    if ctx.cap_analysis.caps.contains_key(&push.cap_name) {
        let cap_c = mangle_ident(&push.cap_name);
        let _ = writeln!(
            out,
            "{indent}    faro_caps->cap_{cap_c} = faro_cap_frame_{k}.prev;"
        );
    }
    let _ = writeln!(out, "{indent}    faro_cap_active_{k} = false;");
    if !push.is_inout {
        if let Some(drop_fn) = ctx.types.drop_fn_name(&push.val_ty) {
            let val_c = c_ty_str(ctx.types, &push.val_ty)?;
            let zero = zero_init_for_ty(ctx.program, ctx.types, &push.val_ty)?;
            let _ = writeln!(out, "{indent}    {drop_fn}(faro_cap_val_{k});");
            let _ = writeln!(out, "{indent}    faro_cap_val_{k} = ({val_c}){zero};");
        }
    }
    let _ = writeln!(out, "{indent}}}");
    Ok(())
}

fn emit_cap_exit_cleanup(ctx: &FnEmitCtx<'_, '_>, out: &mut String, indent: &str) {
    for cap_name in &ctx.cap_stack_plan.pushed_caps {
        if ctx.cap_analysis.caps.contains_key(cap_name) {
            let cap_c = mangle_ident(cap_name);
            let _ = writeln!(
                out,
                "{indent}faro_caps->cap_{cap_c} = faro_saved_cap_{cap_c};"
            );
        }
    }
    for push in ctx.cap_stack_plan.pushes.iter().rev() {
        if !push.is_inout {
            if let Some(drop_fn) = ctx.types.drop_fn_name(&push.val_ty) {
                let k = push.index;
                let _ = writeln!(
                    out,
                    "{indent}if (faro_cap_active_{k}) {{ faro_cap_active_{k} = false; {drop_fn}(faro_cap_val_{k}); }}"
                );
            }
        }
    }
}

fn emit_stmt(
    ctx: &mut FnEmitCtx<'_, '_>,
    stmt_idx: usize,
    stmt: &MirStmt,
    after_ops: Option<&Vec<RcOp>>,
    narrow_state: &mut BTreeMap<String, NarrowFact>,
    out: &mut String,
) -> Result<(), String> {
    let span = &ctx.func.span.clone();
    match stmt {
        MirStmt::Assign(dst, rvalue) => {
            // When assigning to a projected place (e.g. `v[0] = expr`), evaluate non-constant
            // RHS expressions into a temporary before calling `lower_place_expr_normal_mut(dst)`
            // so `faro_vec_get_mut` does not CoW-detach a vector just duped for the RHS.
            let eval_rhs_first =
                !dst.projections.is_empty() && !matches!(rvalue, Rvalue::Use(Operand::Const(_)));
            let rhs_tmp = if eval_rhs_first {
                let dst_base_ty = ctx.local_ty(dst.local)?.clone();
                let dst_ty = ctx.step_place_ty(dst_base_ty, &dst.projections)?;
                let c_ty = c_ty_str(ctx.types, &dst_ty)?;
                let zero = zero_init_for_ty(ctx.program, ctx.types, &dst_ty)?;
                let tmp = ctx.next_tmp("rhs");
                let _ = writeln!(out, "    {c_ty} {tmp} = {zero};");
                emit_rvalue_assign(ctx, dst, &tmp, &dst_ty, rvalue, narrow_state, out)?;
                Some(tmp)
            } else {
                None
            };

            let (dst_expr, dst_ty) = ctx.lower_place_expr_normal_mut(dst, span, out, "    ")?;

            // Save any DropOld / DropOldPlace values before executing the assignment.
            let saved_olds = if let Some(ops) = after_ops {
                collect_drop_old_ops(ctx, ops, dst, &dst_expr, span, out, "    ")?
            } else {
                Vec::new()
            };

            if let Some(tmp) = rhs_tmp {
                let _ = writeln!(out, "    {dst_expr} = {tmp};");
            } else {
                emit_rvalue_assign(ctx, dst, &dst_expr, &dst_ty, rvalue, narrow_state, out)?;
            }
            if dst.projections.is_empty() {
                ctx.cur_error_side.remove(&dst.local);
            }
            update_alias_maps_for_stmt(stmt, &mut ctx.cur_static_aliases, &mut ctx.cur_const_strs);
            invalidate_narrowing_for_place(narrow_state, dst);

            if let Some(ops) = after_ops {
                let mut old_iter = saved_olds.into_iter();
                for op in ops {
                    match op {
                        RcOp::Dup(l) => ctx.emit_rc_op(&RcOp::Dup(*l), span, out, "    ")?,
                        RcOp::DropOld(_) | RcOp::DropOldPlace(_) => {
                            if let Some((old_var, old_ty)) = old_iter.next() {
                                if let Some(drop_fn) = ctx.types.drop_fn_name(&old_ty) {
                                    let _ = writeln!(out, "    {drop_fn}({old_var});");
                                }
                            }
                        }
                        RcOp::Drop(l) => ctx.emit_rc_op(&RcOp::Drop(*l), span, out, "    ")?,
                        other => ctx.emit_rc_op(other, span, out, "    ")?,
                    }
                }
            }
        }
        MirStmt::WriteStatic { name, value } => {
            let st_ty = ctx
                .program
                .statics
                .iter()
                .find(|s| &s.name == name)
                .map(|s| s.ty.clone())
                .ok_or_else(|| format!("undefined static `{name}`"))?;
            let gname = static_global_c_name(name);
            let val_expr = ctx.lower_operand_expr_cur(value, Some(&st_ty), span, out, "    ")?;
            if let Some(drop_fn) = ctx.types.drop_fn_name(&st_ty) {
                let c_ty = c_ty_str(ctx.types, &st_ty)?;
                let old_var = ctx.next_tmp("old_static");
                let _ = writeln!(out, "    {c_ty} {old_var} = {gname};");
                let _ = writeln!(out, "    {gname} = {val_expr};");
                let _ = writeln!(out, "    {drop_fn}({old_var});");
            } else {
                let _ = writeln!(out, "    {gname} = {val_expr};");
            }
        }
        MirStmt::DiscardUnique { local, span: _ } => {
            let ty = ctx.local_ty_cur(*local)?;
            let lv = ctx.local_lvalue_cur(*local);
            emit_discard_unique_val(ctx, &ty, &lv, true, out, "    ")?;
            ctx.cur_error_side.remove(local);
            if let Some(ops) = after_ops {
                for op in ops {
                    ctx.emit_rc_op(op, span, out, "    ")?;
                }
            }
        }
        MirStmt::ContractCheck {
            kind,
            index,
            label,
            cond,
            loop_header,
            span: check_span,
        } => {
            if ctx.contract_mode == ContractMode::All {
                match kind {
                    ContractKind::LoopInvariant => {
                        let cond_expr = ctx.lower_operand_expr_cur(
                            cond,
                            Some(&Ty::Prim(PrimTy::Bool)),
                            check_span,
                            out,
                            "    ",
                        )?;
                        let msg_lit = c_string_literal(&format!("loop invariant failed: {label}"));
                        let file_lit = c_string_literal(&check_span.file);
                        let offset = check_span.start as u32;
                        let _ = writeln!(out, "    if (!({cond_expr})) {{");
                        let _ = writeln!(
                            out,
                            "        faro_trap(\"contract\", {msg_lit}, {file_lit}, {offset}u);"
                        );
                        let _ = writeln!(out, "    }}");
                    }
                    ContractKind::LoopDecreases => {
                        let key_bb = loop_header.unwrap_or(ctx.cur_bb);
                        let is_u64 = ctx
                            .decreases_vars
                            .get(&(key_bb, *index))
                            .is_some_and(|dv| dv.is_u64);
                        let cond_expr =
                            ctx.lower_operand_expr_cur(cond, None, check_span, out, "    ")?;
                        let cur_var = ctx.next_tmp("dec_cur");
                        let has_var = format!("faro_dec_has_{}_{}", key_bb.0, index);
                        let prev_var = format!("faro_dec_prev_{}_{}", key_bb.0, index);
                        let file_lit = c_string_literal(&check_span.file);
                        let offset = check_span.start as u32;
                        if is_u64 {
                            let _ =
                                writeln!(out, "    uint64_t {cur_var} = (uint64_t)({cond_expr});");
                            let msg_lit = c_string_literal(&format!(
                                "loop decreases did not decrease: {label}"
                            ));
                            let _ =
                                writeln!(out, "    if ({has_var} && {cur_var} >= {prev_var}) {{");
                            let _ = writeln!(
                                out,
                                "        faro_trap(\"contract\", {msg_lit}, {file_lit}, {offset}u);"
                            );
                            let _ = writeln!(out, "    }}");
                        } else {
                            let _ =
                                writeln!(out, "    int64_t {cur_var} = (int64_t)({cond_expr});");
                            let msg_lit =
                                c_string_literal(&format!("loop decreases failed: {label}"));
                            let _ = writeln!(
                                out,
                                "    if ({cur_var} < 0 || ({has_var} && {cur_var} >= {prev_var})) {{"
                            );
                            let _ = writeln!(
                                out,
                                "        faro_trap(\"contract\", {msg_lit}, {file_lit}, {offset}u);"
                            );
                            let _ = writeln!(out, "    }}");
                        }
                        let _ = writeln!(out, "    {has_var} = true;");
                        let _ = writeln!(out, "    {prev_var} = {cur_var};");
                    }
                    ContractKind::Require | ContractKind::Ensure | ContractKind::Onfail => {
                        let cond_expr = ctx.lower_operand_expr_cur(
                            cond,
                            Some(&Ty::Prim(PrimTy::Bool)),
                            check_span,
                            out,
                            "    ",
                        )?;
                        let msg_lit =
                            c_string_literal(&format!("{} failed: {label}", kind.as_str()));
                        let file_lit = c_string_literal(&check_span.file);
                        let offset = check_span.start as u32;
                        let _ = writeln!(out, "    if (!({cond_expr})) {{");
                        let _ = writeln!(
                            out,
                            "        faro_trap(\"contract\", {msg_lit}, {file_lit}, {offset}u);"
                        );
                        let _ = writeln!(out, "    }}");
                    }
                }
            }
            if let Some(ops) = after_ops {
                for op in ops {
                    ctx.emit_rc_op(op, span, out, "    ")?;
                }
            }
        }
        MirStmt::InvariantCheck {
            type_name,
            value,
            is_ctor,
            span: check_span,
        } => {
            if should_check_invariant(ctx.program, type_name, *is_ctor, ctx.contract_mode) {
                let invariants: Vec<MirContractClause> = ctx
                    .program
                    .structs
                    .get(type_name)
                    .map(|s| s.invariants.clone())
                    .unwrap_or_default();
                if !invariants.is_empty() {
                    let val_ty = ctx
                        .program
                        .get_fn(invariants[0].eval_fn)
                        .and_then(|f| f.params.first().map(|p| p.ty.clone()))
                        .unwrap_or_else(|| Ty::Named {
                            name: type_name.clone(),
                            args: Vec::new(),
                        });
                    let val_c = c_ty_str(ctx.types, &val_ty)?;
                    let val_expr =
                        ctx.lower_operand_expr_cur(value, Some(&val_ty), check_span, out, "    ")?;
                    let val_tmp = ctx.next_tmp("inv_val");
                    let _ = writeln!(out, "    {val_c} {val_tmp} = {val_expr};");
                    let file_lit = c_string_literal(&check_span.file);
                    let offset = check_span.start as u32;
                    for inv in &invariants {
                        let c_fn = ctx
                            .fn_names
                            .get(&inv.eval_fn)
                            .ok_or_else(|| format!("missing invariant fn {}", inv.eval_fn))?;
                        let expects_inout = ctx
                            .program
                            .get_fn(inv.eval_fn)
                            .and_then(|f| f.params.first())
                            .is_some_and(|p| p.mode == ParamMode::Inout);
                        let arg = if expects_inout {
                            format!("(&{val_tmp})")
                        } else {
                            val_tmp.clone()
                        };
                        let mut inv_args = vec![arg];
                        if ctx.fn_uses_caps(inv.eval_fn) {
                            inv_args.push("faro_caps".to_string());
                        }
                        let msg_lit = c_string_literal(&format!(
                            "invariant failed on `{type_name}`: {}",
                            inv.label
                        ));
                        let _ = writeln!(out, "    if (!{c_fn}({})) {{", inv_args.join(", "));
                        let _ = writeln!(
                            out,
                            "        faro_trap(\"contract\", {msg_lit}, {file_lit}, {offset}u);"
                        );
                        let _ = writeln!(out, "    }}");
                    }
                }
            }
            if let Some(ops) = after_ops {
                for op in ops {
                    ctx.emit_rc_op(op, span, out, "    ")?;
                }
            }
        }
        MirStmt::PushCap {
            cap_name,
            value,
            inout_place,
            span: push_span,
        } => {
            let k = *ctx
                .cap_stack_plan
                .push_index_by_site
                .get(&(ctx.cur_bb, stmt_idx))
                .ok_or_else(|| {
                    format!(
                        "missing PushCap index at {:?}:{} in `{}`",
                        ctx.cur_bb, stmt_idx, ctx.func.name
                    )
                })?;
            let push_ty = ctx.cap_stack_plan.pushes[k].val_ty.clone();
            let self_ptr_expr = if let Some(place) = inout_place {
                let (place_expr, _) =
                    ctx.lower_place_expr_normal_mut(place, push_span, out, "    ")?;
                format!("(&({place_expr}))")
            } else {
                let val_expr =
                    ctx.lower_operand_expr_cur(value, Some(&push_ty), push_span, out, "    ")?;
                if let Some(drop_fn) = ctx.types.drop_fn_name(&push_ty) {
                    let _ = writeln!(
                        out,
                        "    if (faro_cap_active_{k}) {{ {drop_fn}(faro_cap_val_{k}); }}"
                    );
                }
                let _ = writeln!(out, "    faro_cap_val_{k} = {val_expr};");
                format!("(&faro_cap_val_{k})")
            };
            if let Some(mode) = ctx.cap_analysis.caps.get(cap_name) {
                let cap_c = mangle_ident(cap_name);
                match mode {
                    CapDispatchMode::Devirtualized { .. } => {
                        let _ = writeln!(out, "    faro_cap_frame_{k}.self = {self_ptr_expr};");
                    }
                    CapDispatchMode::Dynamic => {
                        let cap_impls_map: BTreeMap<String, BTreeMap<String, MirFnId>> = ctx
                            .program
                            .cap_impls
                            .iter()
                            .filter(|((c, _), _)| c == cap_name)
                            .map(|((_, imp), ops)| (imp.clone(), ops.clone()))
                            .collect();
                        let impl_name = resolve_impl_name_for_ty(&push_ty, Some(&cap_impls_map))
                            .ok_or_else(|| {
                                format!(
                                    "cannot resolve impl type `{}` for dynamic cap `{cap_name}`",
                                    push_ty.display()
                                )
                            })?;
                        if !cap_impls_map.contains_key(&impl_name) {
                            return Err(format!(
                                "missing impl of dynamic cap `{cap_name}` for `{impl_name}`"
                            ));
                        }
                        let vt_name = cap_vtable_c_name(cap_name, &impl_name);
                        let _ = writeln!(
                            out,
                            "    faro_cap_frame_{k}.self = (void *){self_ptr_expr};"
                        );
                        let _ = writeln!(out, "    faro_cap_frame_{k}.vtable = &{vt_name};");
                    }
                }
                if !ctx.cap_stack_plan.needs_runtime_stack {
                    let _ = writeln!(
                        out,
                        "    if (!faro_cap_active_{k}) {{\n\
                         \x20       faro_cap_frame_{k}.prev = faro_caps->cap_{cap_c};\n\
                         \x20       faro_caps->cap_{cap_c} = &faro_cap_frame_{k};\n\
                         \x20       faro_cap_active_{k} = true;\n\
                         \x20   }}"
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "    if (!faro_cap_active_{k}) {{\n\
                         \x20       faro_cap_frame_{k}.prev = faro_caps->cap_{cap_c};\n\
                         \x20       faro_caps->cap_{cap_c} = &faro_cap_frame_{k};\n\
                         \x20       faro_cap_active_{k} = true;\n\
                         \x20       faro_cap_stk[faro_cap_sp++] = {k};\n\
                         \x20   }}"
                    );
                }
            } else {
                if ctx.cap_stack_plan.needs_runtime_stack {
                    let _ = writeln!(
                        out,
                        "    if (!faro_cap_active_{k}) {{\n\
                         \x20       faro_cap_stk[faro_cap_sp++] = {k};\n\
                         \x20   }}"
                    );
                }
                let _ = writeln!(out, "    faro_cap_active_{k} = true;");
            }
            if let Some(ops) = after_ops {
                for op in ops {
                    ctx.emit_rc_op(op, span, out, "    ")?;
                }
            }
        }
        MirStmt::PopCap => {
            if let Some(candidates) = ctx
                .cap_stack_plan
                .pop_targets
                .get(&(ctx.cur_bb, stmt_idx))
                .cloned()
            {
                if candidates.len() == 1 && !ctx.cap_stack_plan.needs_runtime_stack {
                    emit_cap_pop_for_idx(ctx, candidates[0], out, "    ")?;
                } else if !candidates.is_empty() {
                    out.push_str("    if (faro_cap_sp > 0u) {\n");
                    out.push_str("        switch (faro_cap_stk[--faro_cap_sp]) {\n");
                    for k in candidates {
                        let _ = writeln!(out, "            case {k}:");
                        emit_cap_pop_for_idx(ctx, k, out, "                ")?;
                        out.push_str("                break;\n");
                    }
                    out.push_str("            default:\n                break;\n");
                    out.push_str("        }\n");
                    out.push_str("    }\n");
                }
            }
            if let Some(ops) = after_ops {
                for op in ops {
                    ctx.emit_rc_op(op, span, out, "    ")?;
                }
            }
        }
        MirStmt::Nop => {
            if let Some(ops) = after_ops {
                for op in ops {
                    ctx.emit_rc_op(op, span, out, "    ")?;
                }
            }
        }
    }
    Ok(())
}

fn emit_rvalue_assign(
    ctx: &mut FnEmitCtx<'_, '_>,
    dst_place: &Place,
    dst_expr: &str,
    dst_ty: &Ty,
    rvalue: &Rvalue,
    narrow_state: &BTreeMap<String, NarrowFact>,
    out: &mut String,
) -> Result<(), String> {
    let span = &ctx.func.span.clone();
    if let Rvalue::ArrayRepeat { elem, count } = rvalue {
        let Ty::Array(elem_ty, len) = dst_ty else {
            return Err(format!(
                "ArrayRepeat destination must be fixed array, got `{}`",
                dst_ty.display()
            ));
        };
        let elem_expr = ctx.lower_operand_expr_cur(elem, Some(elem_ty), span, out, "    ")?;
        let _count_expr = ctx.lower_operand_expr_cur(count, None, span, out, "    ")?;
        let arr_c = c_ty_str(ctx.types, dst_ty)?;
        let elem_c = c_ty_str(ctx.types, elem_ty)?;
        let rep_elem = ctx.next_tmp("rep_elem");
        let rep_arr = ctx.next_tmp("rep_arr");
        let _ = writeln!(out, "    {elem_c} {rep_elem} = {elem_expr};");
        let _ = writeln!(out, "    {arr_c} {rep_arr} = {{0}};");
        if *len == 0 {
            if let Some(drop_fn) = ctx.types.drop_fn_name(elem_ty) {
                let _ = writeln!(out, "    {drop_fn}({rep_elem});");
            } else {
                let _ = writeln!(out, "    (void){rep_elem};");
            }
        } else {
            let idx_var = ctx.next_tmp("rep_i");
            let _ = writeln!(
                out,
                "    for (size_t {idx_var} = 0u; {idx_var} < {len}u; {idx_var} += 1u) {{"
            );
            if let Some(dup_fn) = ctx.types.dup_fn_name(elem_ty) {
                let _ = writeln!(
                    out,
                    "        {rep_arr}.data[{idx_var}] = ({idx_var} == 0u) ? {rep_elem} : {dup_fn}({rep_elem});"
                );
            } else {
                let _ = writeln!(out, "        {rep_arr}.data[{idx_var}] = {rep_elem};");
            }
            let _ = writeln!(out, "    }}");
        }
        let _ = writeln!(out, "    {dst_expr} = {rep_arr};");
        return Ok(());
    }

    if let Rvalue::Array(ops) = rvalue {
        match dst_ty {
            Ty::Named { name, args }
                if matches!(name.as_str(), "Slice" | "MutSlice" | "StaticSlice") =>
            {
                if ops.is_empty() {
                    let _ = writeln!(
                        out,
                        "    {dst_expr} = ((FaroSlice){{ .ptr = NULL, .len = 0u }});"
                    );
                    return Ok(());
                }
                let elem_ty = args
                    .first()
                    .cloned()
                    .ok_or_else(|| format!("{name} missing element type"))?;
                let len = ops.len();
                let buf_name = ctx.next_tmp("sbuf");
                let drop_opt = ctx.types.drop_fn_name(&elem_ty);
                let needs_drop = drop_opt.is_some();
                ctx.slice_bufs
                    .push((buf_name.clone(), elem_ty.clone(), len, needs_drop));
                let elem_c = c_ty_str(ctx.types, &elem_ty)?;
                let mut tmp_vars = Vec::with_capacity(len);
                for op in ops {
                    let e = ctx.lower_operand_expr_cur(op, Some(&elem_ty), span, out, "    ")?;
                    let tv = ctx.next_tmp("sbe");
                    let _ = writeln!(out, "    {elem_c} {tv} = {e};");
                    tmp_vars.push(tv);
                }
                if let Some(drop_fn) = drop_opt {
                    let idx_var = ctx.next_tmp("sbi");
                    let _ = writeln!(out, "    if ({buf_name}_init) {{");
                    let _ = writeln!(
                        out,
                        "        for (size_t {idx_var} = 0u; {idx_var} < {len}u; {idx_var} += 1u) {{\n\
                         \x20           {drop_fn}({buf_name}[{idx_var}]);\n\
                         \x20       }}"
                    );
                    let _ = writeln!(out, "        {buf_name}_init = false;");
                    let _ = writeln!(out, "    }}");
                }
                for (i, tv) in tmp_vars.into_iter().enumerate() {
                    let _ = writeln!(out, "    {buf_name}[{i}] = {tv};");
                }
                if needs_drop {
                    let _ = writeln!(out, "    {buf_name}_init = true;");
                }
                let _ = writeln!(
                    out,
                    "    {dst_expr} = ((FaroSlice){{ .ptr = {buf_name}, .len = {len}u }});"
                );
                return Ok(());
            }
            Ty::Named { name, args } if name == "Vec" => {
                if ctx.freestanding {
                    return Err(
                        "Vec literal requires Alloc and is not available in freestanding mode"
                            .to_string(),
                    );
                }
                let elem_ty = args
                    .first()
                    .cloned()
                    .ok_or_else(|| "Vec missing element type".to_string())?;
                let elem_c = c_ty_str(ctx.types, &elem_ty)?;
                let elem_ops =
                    crate::builtins::ensure_elem_ops(ctx.program, ctx.helpers, &elem_ty)?;
                let v_var = ctx.next_tmp("vec_lit");
                let _ = writeln!(
                    out,
                    "    FaroVec {v_var} = faro_vec_with_capacity({elem_ops}, {}u);",
                    ops.len()
                );
                for op in ops {
                    let e_expr =
                        ctx.lower_operand_expr_cur(op, Some(&elem_ty), span, out, "    ")?;
                    let e_var = ctx.next_tmp("ve");
                    let _ = writeln!(out, "    {elem_c} {e_var} = {e_expr};");
                    let _ = writeln!(out, "    faro_vec_push(&{v_var}, &{e_var});");
                }
                let _ = writeln!(out, "    {dst_expr} = {v_var};");
                return Ok(());
            }
            _ => {}
        }
    }

    if let Rvalue::ExtractField { base, index: 0 } = rvalue {
        let is_ok_arm = match base {
            Operand::Copy(p) | Operand::Move(p) => {
                narrow_state.get(&p.to_string()) == Some(&NarrowFact::ResultSide(true))
            }
            Operand::Const(_) => false,
        };
        if !is_ok_arm
            && dst_place.projections.is_empty()
            && ctx.eu_checked_locals.contains(&dst_place.local)
        {
            let base_ty = normalize_ty(&ctx.resolve_operand_ty_cur(base)?);
            if let (
                Ty::Named { name, args },
                Ty::Named {
                    name: dst_enum_name,
                    ..
                },
            ) = (&base_ty, dst_ty)
            {
                if name == "Result" {
                    if let Some(eu_ty @ Ty::ErrorUnion(_)) = args.get(1) {
                        let base_expr =
                            ctx.lower_operand_expr_cur(base, None, span, out, "    ")?;
                        let base_c = c_ty_str(ctx.types, &base_ty)?;
                        let eu_c = c_ty_str(ctx.types, eu_ty)?;
                        let dst_c = c_ty_str(ctx.types, dst_ty)?;
                        let zero = zero_init_for_ty(ctx.program, ctx.types, dst_ty)?;
                        let e_tag = mangle_ident(dst_enum_name);
                        let e_field = mangle_field_name(dst_enum_name);
                        let scrut_tmp = ctx.next_tmp("eu_scrut");
                        let _ = writeln!(out, "    {base_c} {scrut_tmp} = {base_expr};");
                        let _ = writeln!(
                            out,
                            "    l_{}_eu_ok = ({scrut_tmp}.u.err.tag == {eu_c}_TAG_{e_tag});",
                            dst_place.local.0
                        );
                        let _ = writeln!(
                            out,
                            "    {dst_expr} = l_{}_eu_ok ? {scrut_tmp}.u.err.u.{e_field} : ({dst_c}){zero};",
                            dst_place.local.0
                        );
                        return Ok(());
                    }
                }
            }
        }
    }

    let expr = lower_rvalue_expr(ctx, dst_ty, rvalue, narrow_state, out)?;
    let _ = writeln!(out, "    {dst_expr} = {expr};");
    Ok(())
}

fn lower_rvalue_expr(
    ctx: &mut FnEmitCtx<'_, '_>,
    dst_ty: &Ty,
    rvalue: &Rvalue,
    narrow_state: &BTreeMap<String, NarrowFact>,
    out: &mut String,
) -> Result<String, String> {
    let span = &ctx.func.span.clone();
    let file_lit = c_string_literal(&span.file);
    let offset = span.start as u32;

    match rvalue {
        Rvalue::Use(op) => ctx.lower_operand_expr_cur(op, Some(dst_ty), span, out, "    "),
        Rvalue::Unary(op, inner) => {
            let inner_ty = normalize_ty(&ctx.resolve_operand_ty_cur(inner)?);
            let val = ctx.lower_operand_expr_cur(inner, None, span, out, "    ")?;
            match op {
                UnaryOp::Neg => match &inner_ty {
                    Ty::Prim(PrimTy::F32 | PrimTy::F64) => Ok(format!("(-({val}))")),
                    Ty::Prim(p) => {
                        let suffix = signed_arith_suffix(*p).ok_or_else(|| {
                            format!("unary negation unsupported for `{}`", inner_ty.display())
                        })?;
                        Ok(format!("faro_neg_{suffix}({val}, {file_lit}, {offset}u)"))
                    }
                    _ => Err(format!(
                        "unary negation unsupported for `{}`",
                        inner_ty.display()
                    )),
                },
                UnaryOp::Not => match &inner_ty {
                    Ty::Prim(PrimTy::Bool) => Ok(format!("(!({val}))")),
                    Ty::Prim(p) if int_arith_suffix(*p).is_some() => {
                        let c_ty = c_ty_str(ctx.types, &inner_ty)?;
                        Ok(format!("(({c_ty})(~({val})))"))
                    }
                    _ => Err(format!(
                        "unary not unsupported for `{}`",
                        inner_ty.display()
                    )),
                },
            }
        }
        Rvalue::Binary(op, lhs, rhs) => {
            let lhs_ty = normalize_ty(&ctx.resolve_operand_ty_cur(lhs)?);
            let rhs_ty = normalize_ty(&ctx.resolve_operand_ty_cur(rhs)?);
            let lhs_expr = ctx.lower_operand_expr_cur(lhs, None, span, out, "    ")?;
            let rhs_expr = ctx.lower_operand_expr_cur(rhs, None, span, out, "    ")?;
            lower_binary_expr(
                ctx, *op, dst_ty, &lhs_ty, &rhs_ty, &lhs_expr, &rhs_expr, &file_lit, offset,
            )
        }
        Rvalue::Tuple(ops) => {
            if ops.is_empty() {
                return Ok("((FaroUnit){0})".to_string());
            }
            let c_ty = c_ty_str(ctx.types, dst_ty)?;
            let elem_tys = match dst_ty {
                Ty::Tuple(ts) => Some(ts.as_slice()),
                _ => None,
            };
            let mut fields = Vec::with_capacity(ops.len());
            for (i, op) in ops.iter().enumerate() {
                let exp = elem_tys.and_then(|ts| ts.get(i));
                let expr = ctx.lower_operand_expr_cur(op, exp, span, out, "    ")?;
                fields.push(format!(".f{i} = {expr}"));
            }
            Ok(format!("(({c_ty}){{ {} }})", fields.join(", ")))
        }
        Rvalue::Array(ops) => {
            let c_ty = c_ty_str(ctx.types, dst_ty)?;
            match dst_ty {
                Ty::Array(elem_ty, len) => {
                    if *len == 0 || ops.is_empty() {
                        Ok(format!("(({c_ty}){{ 0 }})"))
                    } else {
                        let mut elems = Vec::with_capacity(ops.len());
                        for op in ops {
                            elems.push(ctx.lower_operand_expr_cur(
                                op,
                                Some(elem_ty),
                                span,
                                out,
                                "    ",
                            )?);
                        }
                        Ok(format!(
                            "(({c_ty}){{ .data = {{ {} }} }})",
                            elems.join(", ")
                        ))
                    }
                }
                _ => Err(format!(
                    "Rvalue::Array destination `{}` not supported",
                    dst_ty.display()
                )),
            }
        }
        Rvalue::ArrayRepeat { .. } => {
            unreachable!("ArrayRepeat handled in emit_rvalue_assign")
        }
        Rvalue::Struct { type_name, fields } => {
            let sty = Ty::Named {
                name: type_name.clone(),
                args: Vec::new(),
            };
            let c_ty = c_ty_str(ctx.types, &sty)?;
            if fields.is_empty() {
                Ok(format!("(({c_ty}){{ 0 }})"))
            } else {
                let sdef_fields = ctx
                    .program
                    .structs
                    .get(type_name)
                    .map(|s| s.fields.clone())
                    .or_else(|| builtin_struct_fields(type_name))
                    .unwrap_or_default();
                let mut inits = Vec::with_capacity(fields.len());
                for (fname, op) in fields {
                    let cf = mangle_field_name(fname);
                    let exp = sdef_fields.iter().find(|(n, _)| n == fname).map(|(_, t)| t);
                    let expr = ctx.lower_operand_expr_cur(op, exp, span, out, "    ")?;
                    inits.push(format!(".{cf} = {expr}"));
                }
                Ok(format!("(({c_ty}){{ {} }})", inits.join(", ")))
            }
        }
        Rvalue::Enum {
            enum_name,
            variant,
            fields,
        } => {
            let ety = Ty::Named {
                name: enum_name.clone(),
                args: Vec::new(),
            };
            let c_ty = c_ty_str(ctx.types, &ety)?;
            let is_tagged = ctx
                .program
                .enum_payloads
                .get(enum_name)
                .is_some_and(|m| m.values().any(|ts| !ts.is_empty()));
            if !is_tagged {
                let v_ident = mangle_ident(variant);
                Ok(format!("{c_ty}_V_{v_ident}"))
            } else {
                let v_tag = mangle_ident(variant);
                if fields.is_empty() {
                    Ok(format!("(({c_ty}){{ .tag = {c_ty}_TAG_{v_tag} }})"))
                } else {
                    let v_field = mangle_field_name(variant);
                    let ptys = ctx
                        .program
                        .enum_payloads
                        .get(enum_name)
                        .and_then(|m| m.get(variant))
                        .cloned()
                        .unwrap_or_default();
                    let mut inits = Vec::with_capacity(fields.len());
                    for (i, op) in fields.iter().enumerate() {
                        let exp = ptys.get(i);
                        let expr = ctx.lower_operand_expr_cur(op, exp, span, out, "    ")?;
                        inits.push(format!(".f{i} = {expr}"));
                    }
                    Ok(format!(
                        "(({c_ty}){{ .tag = {c_ty}_TAG_{v_tag}, .u = {{ .{v_field} = {{ {} }} }} }})",
                        inits.join(", ")
                    ))
                }
            }
        }
        Rvalue::WrapOption(opt_op) => {
            let c_ty = c_ty_str(ctx.types, dst_ty)?;
            match opt_op {
                Some(op) => {
                    let inner = match dst_ty {
                        Ty::Named { name, args } if name == "Option" => args.first(),
                        _ => None,
                    };
                    let expr = ctx.lower_operand_expr_cur(op, inner, span, out, "    ")?;
                    Ok(format!("(({c_ty}){{ .is_some = true, .value = {expr} }})"))
                }
                None => Ok(format!("(({c_ty}){{ .is_some = false }})")),
            }
        }
        Rvalue::WrapResult { is_ok, value } => {
            let c_ty = c_ty_str(ctx.types, dst_ty)?;
            let val_ty = ctx.resolve_operand_ty_cur(value)?;
            let expected = match dst_ty {
                Ty::Named { name, args } if name == "Result" => {
                    if *is_ok {
                        args.first()
                    } else {
                        args.get(1)
                    }
                }
                _ => None,
            };
            let expr = ctx.lower_operand_expr_cur(value, expected, span, out, "    ")?;
            if *is_ok {
                Ok(format!(
                    "(({c_ty}){{ .is_ok = true, .u = {{ .ok = {expr} }} }})"
                ))
            } else {
                let coerced = if let Ty::Named { name, args } = dst_ty {
                    if name == "Result" {
                        if let Some(err_ty) = args.get(1) {
                            coerce_err_expr(ctx, &expr, &val_ty, err_ty)?
                        } else {
                            expr
                        }
                    } else {
                        expr
                    }
                } else {
                    expr
                };
                Ok(format!(
                    "(({c_ty}){{ .is_ok = false, .u = {{ .err = {coerced} }} }})"
                ))
            }
        }
        Rvalue::PlaceRef { place, is_mut } => {
            let (p_expr, _) = if *is_mut {
                ctx.lower_place_expr_cur_mut(place, span, out, "    ")?
            } else {
                ctx.lower_place_expr_cur(place, span, out, "    ")?
            };
            Ok(format!("(&({p_expr}))"))
        }
        Rvalue::ReadStatic(name) => {
            let st_ty = ctx
                .program
                .statics
                .iter()
                .find(|s| &s.name == name)
                .map(|s| s.ty.clone())
                .ok_or_else(|| format!("undefined static `{name}`"))?;
            let gname = static_global_c_name(name);
            if let Some(dup_fn) = ctx.types.dup_fn_name(&st_ty) {
                Ok(format!("{dup_fn}({gname})"))
            } else {
                Ok(gname)
            }
        }
        Rvalue::ReadConst(name) => {
            let init_fn_id = ctx
                .program
                .consts
                .get(name)
                .copied()
                .ok_or_else(|| format!("undefined const `{name}`"))?;
            let const_ty = ctx
                .program
                .get_fn(init_fn_id)
                .ok_or_else(|| format!("missing const init fn {init_fn_id}"))?
                .ret_ty
                .clone();
            let getter = const_getter_c_name(name);
            if let Some(dup_fn) = ctx.types.dup_fn_name(&const_ty) {
                Ok(format!("{dup_fn}({getter}())"))
            } else {
                Ok(format!("{getter}()"))
            }
        }
        Rvalue::Len(op) => {
            let op_ty = normalize_ty(&ctx.resolve_operand_ty_cur(op)?);
            let val = ctx.lower_operand_expr_cur(op, None, span, out, "    ")?;
            match &op_ty {
                Ty::Array(_, len) => Ok(format!("((size_t){len}u)")),
                Ty::Tuple(elems) => Ok(format!("((size_t){}u)", elems.len())),
                Ty::Prim(PrimTy::String | PrimTy::Str | PrimTy::StaticStr) => {
                    Ok(format!("faro_str_len({val})"))
                }
                Ty::Named { name, .. } => match name.as_str() {
                    "String" | "str" => Ok(format!("faro_str_len({val})")),
                    "Slice" | "MutSlice" | "StaticSlice" => Ok(format!("({val}.len)")),
                    "Vec" | "Bytes" => Ok(format!("faro_vec_len({val})")),
                    "Map" => Ok(format!("faro_map_len({val})")),
                    "Store" => Ok(format!("faro_store_len({val})")),
                    _ => Err(format!("len() unsupported on `{}`", op_ty.display())),
                },
                _ => Err(format!("len() unsupported on `{}`", op_ty.display())),
            }
        }
        Rvalue::Discriminant(op) => {
            let op_ty = normalize_ty(&ctx.resolve_operand_ty_cur(op)?);
            let val = ctx.lower_operand_expr_cur(op, None, span, out, "    ")?;
            match &op_ty {
                Ty::Named { name, .. } if name == "Option" => {
                    Ok(format!("((size_t)({val}.is_some ? 1u : 0u))"))
                }
                Ty::Named { name, .. } if name == "Result" => {
                    Ok(format!("((size_t)({val}.is_ok ? 0u : 1u))"))
                }
                Ty::Named { name, .. }
                    if ctx.program.enums.contains_key(name)
                        || matches!(name.as_str(), "AllocErr" | "Ordering" | "IoErr") =>
                {
                    let has_payload = ctx
                        .program
                        .enum_payloads
                        .get(name)
                        .is_some_and(|m| m.values().any(|ts| !ts.is_empty()));
                    if has_payload {
                        Ok(format!("((size_t)({val}.tag))"))
                    } else {
                        Ok(format!("((size_t)({val}))"))
                    }
                }
                _ => Err(format!(
                    "discriminant() unsupported on `{}`",
                    op_ty.display()
                )),
            }
        }
        Rvalue::ExtractField { base, index } => {
            let base_ty = normalize_ty(&ctx.resolve_operand_ty_cur(base)?);
            let base_expr = ctx.lower_operand_expr_cur(base, None, span, out, "    ")?;
            let base_narrow = match base {
                Operand::Copy(p) | Operand::Move(p) => narrow_state.get(&p.to_string()),
                Operand::Const(_) => None,
            };
            match &base_ty {
                Ty::Tuple(elems) => {
                    if *index >= elems.len() {
                        return Err(format!(
                            "tuple ExtractField index {index} out of bounds for `{}`",
                            base_ty.display()
                        ));
                    }
                    Ok(format!("({base_expr}.f{index})"))
                }
                Ty::Array(elem, len) => {
                    let _ = writeln!(
                        out,
                        "    faro_slice_bounds_check({index}u, {len}u, {file_lit}, {offset}u);"
                    );
                    if *len == 0 {
                        let elem_c = c_ty_str(ctx.types, elem)?;
                        let elem_zero = zero_init_for_ty(ctx.program, ctx.types, elem)?;
                        Ok(format!("(({elem_c}){elem_zero})"))
                    } else {
                        Ok(format!("({base_expr}.data[{index}u])"))
                    }
                }
                Ty::Range(_) => match *index {
                    0 => Ok(format!("({base_expr}.start)")),
                    1 => Ok(format!("({base_expr}.end)")),
                    _ => Err(format!("invalid range field index {index}")),
                },
                Ty::Named { name, .. } if name == "Option" => Ok(format!("({base_expr}.value)")),
                Ty::Named { name, args } if name == "Result" => match base_narrow {
                    Some(NarrowFact::ResultSide(true)) => Ok(format!("({base_expr}.u.ok)")),
                    Some(NarrowFact::ResultSide(false)) => Ok(format!("({base_expr}.u.err)")),
                    _ => {
                        let ok_c = args.first().and_then(|t| ctx.types.c_type_of(t));
                        let err_c = args.get(1).and_then(|t| ctx.types.c_type_of(t));
                        let dst_c = ctx.types.c_type_of(dst_ty);
                        if dst_c.is_some() && ok_c == dst_c && err_c != dst_c {
                            Ok(format!("({base_expr}.u.ok)"))
                        } else if dst_c.is_some() && err_c == dst_c && ok_c != dst_c {
                            Ok(format!("({base_expr}.u.err)"))
                        } else if ok_c.is_some() && ok_c == err_c {
                            Ok(format!(
                                "({base_expr}.is_ok ? {base_expr}.u.ok : {base_expr}.u.err)"
                            ))
                        } else {
                            Err(format!(
                                "cannot disambiguate Result ExtractField for `{}`",
                                base_ty.display()
                            ))
                        }
                    }
                },
                Ty::Named { name, .. }
                    if ctx.program.enums.contains_key(name)
                        || matches!(name.as_str(), "AllocErr" | "Ordering" | "IoErr") =>
                {
                    let payloads = ctx.program.enum_payloads.get(name).ok_or_else(|| {
                        format!("enum `{name}` has no payload variants for ExtractField")
                    })?;
                    let variant = match base_narrow {
                        Some(NarrowFact::EnumVariant(v)) => v.clone(),
                        _ => {
                            let matching: Vec<&String> = payloads
                                .iter()
                                .filter(|(_, tys)| tys.len() > *index)
                                .map(|(v, _)| v)
                                .collect();
                            if matching.len() == 1 {
                                matching[0].clone()
                            } else {
                                return Err(format!(
                                    "cannot disambiguate enum `{name}` variant for ExtractField({index})"
                                ));
                            }
                        }
                    };
                    let v_field = mangle_field_name(&variant);
                    Ok(format!("({base_expr}.u.{v_field}.f{index})"))
                }
                _ => Err(format!(
                    "ExtractField unsupported on type `{}`",
                    base_ty.display()
                )),
            }
        }
        Rvalue::MatchTest { scrutinee, test } => {
            let scrut_ty = normalize_ty(&ctx.resolve_operand_ty_cur(scrutinee)?);
            let scrut_expr = ctx.lower_operand_expr_cur(scrutinee, None, span, out, "    ")?;
            let eu_guard = match scrutinee {
                Operand::Copy(p) | Operand::Move(p)
                    if p.projections.is_empty() && ctx.eu_checked_locals.contains(&p.local) =>
                {
                    Some(format!("l_{}_eu_ok", p.local.0))
                }
                _ => None,
            };
            match test {
                MatchTestKind::Bool(b) => {
                    let b_lit = if *b { "true" } else { "false" };
                    Ok(format!("(({scrut_expr}) == {b_lit})"))
                }
                MatchTestKind::Char(ch) => {
                    Ok(format!("(({scrut_expr}) == UINT32_C({}))", *ch as u32))
                }
                MatchTestKind::Int(i) => {
                    let lit = format_int_const(*i, &scrut_ty)?;
                    Ok(format!("(({scrut_expr}) == {lit})"))
                }
                MatchTestKind::Float(v) => {
                    let lit = format_float_const(*v, &scrut_ty)?;
                    Ok(format!("(({scrut_expr}) == {lit})"))
                }
                MatchTestKind::Str(s) => {
                    let sl = c_string_literal(s);
                    Ok(format!(
                        "faro_str_eq({scrut_expr}, faro_str_static({sl}, {}u))",
                        s.len()
                    ))
                }
                MatchTestKind::IsSome => Ok(format!("({scrut_expr}.is_some)")),
                MatchTestKind::IsNone => Ok(format!("(!({scrut_expr}.is_some))")),
                MatchTestKind::IsOk => Ok(format!("({scrut_expr}.is_ok)")),
                MatchTestKind::IsErr => Ok(format!("(!({scrut_expr}.is_ok))")),
                MatchTestKind::EnumVariant { enum_name, variant } => {
                    let ename = match enum_name {
                        Some(n) => n.clone(),
                        None => match &scrut_ty {
                            Ty::Named { name, .. } => name.clone(),
                            _ => {
                                return Err(format!(
                                    "cannot resolve enum name for MatchTest on `{}`",
                                    scrut_ty.display()
                                ));
                            }
                        },
                    };
                    let ety = Ty::Named {
                        name: ename.clone(),
                        args: Vec::new(),
                    };
                    let c_ty = c_ty_str(ctx.types, &ety)?;
                    let has_payload = ctx
                        .program
                        .enum_payloads
                        .get(&ename)
                        .is_some_and(|m| m.values().any(|ts| !ts.is_empty()));
                    let v_ident = mangle_ident(variant);
                    let raw_cmp = if has_payload {
                        format!("(({scrut_expr}).tag == {c_ty}_TAG_{v_ident})")
                    } else {
                        format!("(({scrut_expr}) == {c_ty}_V_{v_ident})")
                    };
                    if let Some(guard) = eu_guard {
                        Ok(format!("({guard} && {raw_cmp})"))
                    } else {
                        Ok(raw_cmp)
                    }
                }
                MatchTestKind::TupleLen(n) => match &scrut_ty {
                    Ty::Tuple(elems) => {
                        Ok(if elems.len() == *n { "true" } else { "false" }.to_string())
                    }
                    _ => Ok("false".to_string()),
                },
            }
        }
        Rvalue::Closure { fn_id, captures } => {
            let tramp = ctx.tramp_name_for_fn(*fn_id, Some(dst_ty));
            let needs_old_ctx = ctx.old_ctx_plan.fn_old_owner.contains_key(fn_id);
            if captures.is_empty() && !needs_old_ctx {
                return Ok(format!(
                    "((FaroClosure){{ .fn_ptr = (void (*)(void)){tramp}, .env = NULL, .mark_mt = NULL }})"
                ));
            }
            if ctx.freestanding {
                return Err(
                    "capturing closure requires Alloc and is not available in freestanding mode"
                        .to_string(),
                );
            }
            let closure_fn = ctx
                .program
                .get_fn(*fn_id)
                .ok_or_else(|| format!("missing closure function {fn_id}"))?;
            let mut cap_exprs = Vec::with_capacity(captures.len());
            for (idx, (_, op)) in captures.iter().enumerate() {
                let cap_ty = closure_fn.params.get(idx).map(|p| &p.ty);
                cap_exprs.push(ctx.lower_operand_expr_cur(op, cap_ty, span, out, "    ")?);
            }
            let env_c = format!("FaroEnv_{}", fn_id.0);
            let needs_drop = !captures.is_empty()
                && closure_env_needs_drop(closure_fn, captures.len(), ctx.types);
            let drop_fn = if needs_drop {
                format!("faro_env_drop_{}", fn_id.0)
            } else {
                "NULL".to_string()
            };
            let mark_mt_fn = if !ctx.freestanding && needs_drop {
                format!("faro_env_mark_mt_{}", fn_id.0)
            } else {
                "NULL".to_string()
            };
            let env_var = ctx.next_tmp("env");
            let _ = writeln!(
                out,
                "    {env_c} *{env_var} = ({env_c} *)faro_rc_alloc(sizeof({env_c}), FARO_TAG_CLOSURE, {drop_fn});"
            );
            for (i, expr) in cap_exprs.into_iter().enumerate() {
                let _ = writeln!(out, "    {env_var}->c{i} = {expr};");
            }
            if needs_old_ctx {
                let _ = writeln!(out, "    {env_var}->old_ctx = faro_old_ctx;");
            }
            Ok(format!(
                "((FaroClosure){{ .fn_ptr = (void (*)(void)){tramp}, .env = {env_var}, .mark_mt = {mark_mt_fn} }})"
            ))
        }
        Rvalue::ReadOld(slot_name) => {
            let Some(&owner_id) = ctx.old_ctx_plan.fn_old_owner.get(&ctx.func.id) else {
                return Err(format!(
                    "Rvalue::ReadOld(`{slot_name}`) in `{}` without active old context",
                    ctx.func.name
                ));
            };
            let Some(&(slot_idx, ref slot_ty)) = ctx
                .old_ctx_plan
                .slots
                .get(&owner_id)
                .and_then(|m| m.get(slot_name))
            else {
                return Err(format!(
                    "missing old(...) slot `{slot_name}` for owner {owner_id}"
                ));
            };
            let field_expr = format!("faro_old_ctx->s_{slot_idx}");
            if let Some(dup_fn) = ctx.types.dup_fn_name(slot_ty) {
                Ok(format!("{dup_fn}({field_expr})"))
            } else {
                Ok(field_expr)
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn lower_binary_expr(
    ctx: &mut FnEmitCtx<'_, '_>,
    op: BinaryOp,
    dst_ty: &Ty,
    lhs_ty: &Ty,
    rhs_ty: &Ty,
    lhs: &str,
    rhs: &str,
    file_lit: &str,
    offset: u32,
) -> Result<String, String> {
    match op {
        BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Rem => {
            if matches!(lhs_ty, Ty::Prim(PrimTy::F32 | PrimTy::F64)) {
                return match op {
                    BinaryOp::Add => Ok(format!("(({lhs}) + ({rhs}))")),
                    BinaryOp::Sub => Ok(format!("(({lhs}) - ({rhs}))")),
                    BinaryOp::Mul => Ok(format!("(({lhs}) * ({rhs}))")),
                    BinaryOp::Div => Ok(format!("(({lhs}) / ({rhs}))")),
                    BinaryOp::Rem => {
                        if ctx.freestanding {
                            return Err(
                                "floating-point remainder is not available in freestanding mode"
                                    .to_string(),
                            );
                        }
                        if matches!(lhs_ty, Ty::Prim(PrimTy::F32)) {
                            Ok(format!("fmodf({lhs}, {rhs})"))
                        } else {
                            Ok(format!("fmod({lhs}, {rhs})"))
                        }
                    }
                    _ => unreachable!(),
                };
            }
            let prim = match lhs_ty {
                Ty::Prim(p) => *p,
                _ => {
                    return Err(format!(
                        "arithmetic operator `{op:?}` unsupported on `{}`",
                        lhs_ty.display()
                    ));
                }
            };
            let suffix = int_arith_suffix(prim).ok_or_else(|| {
                format!(
                    "arithmetic operator `{op:?}` unsupported on `{}`",
                    lhs_ty.display()
                )
            })?;
            let fn_prefix = match op {
                BinaryOp::Add => "faro_add",
                BinaryOp::Sub => "faro_sub",
                BinaryOp::Mul => "faro_mul",
                BinaryOp::Div => "faro_div",
                BinaryOp::Rem => "faro_rem",
                _ => unreachable!(),
            };
            Ok(format!(
                "{fn_prefix}_{suffix}({lhs}, {rhs}, {file_lit}, {offset}u)"
            ))
        }
        BinaryOp::Shl | BinaryOp::Shr => {
            let Ty::Prim(lhs_prim) = lhs_ty else {
                return Err(format!("shift unsupported on `{}`", lhs_ty.display()));
            };
            let Ty::Prim(rhs_prim) = rhs_ty else {
                return Err(format!(
                    "shift amount unsupported on `{}`",
                    rhs_ty.display()
                ));
            };
            let helper =
                ctx.helpers
                    .ensure_shift_helper(op == BinaryOp::Shl, *lhs_prim, *rhs_prim)?;
            Ok(format!("{helper}({lhs}, {rhs}, {file_lit}, {offset}u)"))
        }
        BinaryOp::BitOr | BinaryOp::BitXor | BinaryOp::BitAnd => {
            let c_op = match op {
                BinaryOp::BitOr => "|",
                BinaryOp::BitXor => "^",
                BinaryOp::BitAnd => "&",
                _ => unreachable!(),
            };
            if matches!(lhs_ty, Ty::Prim(PrimTy::Bool)) {
                return match op {
                    BinaryOp::BitOr => Ok(format!("((bool)(({lhs}) || ({rhs})))")),
                    BinaryOp::BitAnd => Ok(format!("((bool)(({lhs}) && ({rhs})))")),
                    BinaryOp::BitXor => Ok(format!("((bool)(({lhs}) != ({rhs})))")),
                    _ => unreachable!(),
                };
            }
            let c_ty = c_ty_str(ctx.types, lhs_ty)?;
            Ok(format!("(({c_ty})(({lhs}) {c_op} ({rhs})))"))
        }
        BinaryOp::And => Ok(format!("(({lhs}) && ({rhs}))")),
        BinaryOp::Or => Ok(format!("(({lhs}) || ({rhs}))")),
        BinaryOp::Eq => ctx.helpers.emit_eq_expr(ctx.program, lhs_ty, lhs, rhs),
        BinaryOp::Ne => {
            let eq = ctx.helpers.emit_eq_expr(ctx.program, lhs_ty, lhs, rhs)?;
            Ok(format!("(!({eq}))"))
        }
        BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
            let cmp_op = match op {
                BinaryOp::Lt => "<",
                BinaryOp::Le => "<=",
                BinaryOp::Gt => ">",
                BinaryOp::Ge => ">=",
                _ => unreachable!(),
            };
            if is_str_ty(lhs_ty) {
                let cmp_fn = ctx.helpers.ensure_str_cmp();
                Ok(format!("({cmp_fn}({lhs}, {rhs}) {cmp_op} 0)"))
            } else {
                Ok(format!("(({lhs}) {cmp_op} ({rhs}))"))
            }
        }
        BinaryOp::Range => {
            let c_ty = c_ty_str(ctx.types, dst_ty)?;
            Ok(format!("(({c_ty}){{ .start = {lhs}, .end = {rhs} }})"))
        }
    }
}

fn is_str_ty(ty: &Ty) -> bool {
    matches!(
        ty,
        Ty::Prim(PrimTy::String | PrimTy::Str | PrimTy::StaticStr) | Ty::StrLit
    ) || matches!(ty, Ty::Named { name, .. } if name == "String" || name == "str")
}

fn int_arith_suffix(prim: PrimTy) -> Option<&'static str> {
    match prim {
        PrimTy::I8 => Some("i8"),
        PrimTy::I16 => Some("i16"),
        PrimTy::I32 => Some("i32"),
        PrimTy::I64 => Some("i64"),
        PrimTy::Isize => Some("isize"),
        PrimTy::U8 => Some("u8"),
        PrimTy::U16 => Some("u16"),
        PrimTy::U32 => Some("u32"),
        PrimTy::U64 => Some("u64"),
        PrimTy::Usize => Some("usize"),
        _ => None,
    }
}

fn signed_arith_suffix(prim: PrimTy) -> Option<&'static str> {
    match prim {
        PrimTy::I8 => Some("i8"),
        PrimTy::I16 => Some("i16"),
        PrimTy::I32 => Some("i32"),
        PrimTy::I64 => Some("i64"),
        PrimTy::Isize => Some("isize"),
        _ => None,
    }
}

fn is_hosted_os_cap(cap_name: &str) -> bool {
    matches!(cap_name, "Fs" | "Env" | "Process" | "Io")
}

fn builtin_cap_op_param_specs(cap_name: &str, op_name: &str) -> Vec<(ParamMode, Option<Ty>)> {
    match (cap_name, op_name) {
        ("Fs", "read_to_string" | "exists" | "is_dir") | ("Env", "var") => {
            vec![(ParamMode::Borrow, Some(Ty::Prim(PrimTy::Str)))]
        }
        ("Fs", "write") => vec![
            (ParamMode::Borrow, Some(Ty::Prim(PrimTy::Str))),
            (ParamMode::Borrow, Some(Ty::Prim(PrimTy::Str))),
        ],
        ("Env", "args") => Vec::new(),
        ("Process", "exec") => vec![
            (ParamMode::Borrow, Some(Ty::Prim(PrimTy::Str))),
            (
                ParamMode::Borrow,
                Some(Ty::Named {
                    name: "Slice".into(),
                    args: vec![Ty::Prim(PrimTy::Str)],
                }),
            ),
        ],
        ("Io", "print" | "eprint") => vec![(ParamMode::Borrow, Some(Ty::Prim(PrimTy::Str)))],
        ("Io", "exit") => vec![(ParamMode::Borrow, Some(Ty::Prim(PrimTy::I32)))],
        _ => Vec::new(),
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_hosted_os_cap_call_from_c_args(
    ctx: &mut FnEmitCtx<'_, '_>,
    cap_name: &str,
    op_name: &str,
    c_args: &[String],
    dst_var: &str,
    expected_ret_ty: Option<&Ty>,
    out: &mut String,
    indent: &str,
) -> Result<(Ty, bool, Ty), String> {
    let io_err = Ty::Named {
        name: "IoErr".into(),
        args: Vec::new(),
    };
    let err_c = c_ty_str(ctx.types, &io_err)?;
    match (cap_name, op_name) {
        ("Fs", "read_to_string") => {
            let path = c_args.first().ok_or("Fs.read_to_string missing path")?;
            let ret_ty = Ty::Named {
                name: "Result".into(),
                args: vec![Ty::Prim(PrimTy::String), io_err.clone()],
            };
            let err_var = ctx.next_tmp("fs_err");
            let _ = writeln!(out, "{indent}int32_t {err_var} = 0;");
            let _ = writeln!(
                out,
                "{indent}if (faro_fs_read_to_string({path}, &{dst_var}.u.ok, &{err_var})) {{"
            );
            let _ = writeln!(out, "{indent}    {dst_var}.is_ok = true;");
            let _ = writeln!(out, "{indent}}} else {{");
            let _ = writeln!(out, "{indent}    {dst_var}.is_ok = false;");
            let _ = writeln!(out, "{indent}    {dst_var}.u.err = ({err_c}){err_var};");
            let _ = writeln!(out, "{indent}}}");
            Ok((ret_ty, true, io_err))
        }
        ("Fs", "write") => {
            let path = c_args.first().ok_or("Fs.write missing path")?;
            let content = c_args.get(1).ok_or("Fs.write missing content")?;
            let ret_ty = Ty::Named {
                name: "Result".into(),
                args: vec![Ty::Prim(PrimTy::Unit), io_err.clone()],
            };
            let err_var = ctx.next_tmp("fs_err");
            let _ = writeln!(out, "{indent}int32_t {err_var} = 0;");
            let _ = writeln!(
                out,
                "{indent}if (faro_fs_write({path}, {content}, &{err_var})) {{"
            );
            let _ = writeln!(out, "{indent}    {dst_var}.is_ok = true;");
            let _ = writeln!(out, "{indent}}} else {{");
            let _ = writeln!(out, "{indent}    {dst_var}.is_ok = false;");
            let _ = writeln!(out, "{indent}    {dst_var}.u.err = ({err_c}){err_var};");
            let _ = writeln!(out, "{indent}}}");
            Ok((ret_ty, true, io_err))
        }
        ("Fs", "exists") => {
            let path = c_args.first().ok_or("Fs.exists missing path")?;
            let _ = writeln!(out, "{indent}{dst_var} = faro_fs_exists({path});");
            Ok((Ty::Prim(PrimTy::Bool), false, Ty::Prim(PrimTy::Unit)))
        }
        ("Fs", "is_dir") => {
            let path = c_args.first().ok_or("Fs.is_dir missing path")?;
            let _ = writeln!(out, "{indent}{dst_var} = faro_fs_is_dir({path});");
            Ok((Ty::Prim(PrimTy::Bool), false, Ty::Prim(PrimTy::Unit)))
        }
        ("Env", "args") => {
            let ret_ty = Ty::Named {
                name: "Vec".into(),
                args: vec![Ty::Prim(PrimTy::String)],
            };
            let _ = writeln!(out, "{indent}{dst_var} = faro_env_args();");
            Ok((ret_ty, false, Ty::Prim(PrimTy::Unit)))
        }
        ("Env", "var") => {
            let key = c_args.first().ok_or("Env.var missing key")?;
            let ret_ty = Ty::Named {
                name: "Option".into(),
                args: vec![Ty::Prim(PrimTy::String)],
            };
            let _ = writeln!(out, "{indent}if (faro_env_var({key}, &{dst_var}.value)) {{");
            let _ = writeln!(out, "{indent}    {dst_var}.is_some = true;");
            let _ = writeln!(out, "{indent}}}");
            Ok((ret_ty, false, Ty::Prim(PrimTy::Unit)))
        }
        ("Process", "exec") => {
            let prog = c_args.first().ok_or("Process.exec missing program")?;
            let pargs = c_args.get(1).ok_or("Process.exec missing args")?;
            let proc_out = Ty::Named {
                name: "ProcessOutput".into(),
                args: Vec::new(),
            };
            let ret_ty = Ty::Named {
                name: "Result".into(),
                args: vec![proc_out, io_err.clone()],
            };
            let err_var = ctx.next_tmp("proc_err");
            let _ = writeln!(out, "{indent}int32_t {err_var} = 0;");
            let _ = writeln!(
                out,
                "{indent}if (faro_process_exec({prog}, {pargs}, &{dst_var}.u.ok.code, &{dst_var}.u.ok.stdout, &{dst_var}.u.ok.stderr, &{err_var})) {{"
            );
            let _ = writeln!(out, "{indent}    {dst_var}.is_ok = true;");
            let _ = writeln!(out, "{indent}}} else {{");
            let _ = writeln!(out, "{indent}    {dst_var}.is_ok = false;");
            let _ = writeln!(out, "{indent}    {dst_var}.u.err = ({err_c}){err_var};");
            let _ = writeln!(out, "{indent}}}");
            Ok((ret_ty, true, io_err))
        }
        ("Io", "print") => {
            let s = c_args.first().ok_or("Io.print missing s")?;
            let _ = writeln!(out, "{indent}faro_io_print({s});");
            let _ = writeln!(out, "{indent}{dst_var} = ((FaroUnit){{0}});");
            Ok((Ty::Prim(PrimTy::Unit), false, Ty::Prim(PrimTy::Unit)))
        }
        ("Io", "eprint") => {
            let s = c_args.first().ok_or("Io.eprint missing s")?;
            let _ = writeln!(out, "{indent}faro_io_eprint({s});");
            let _ = writeln!(out, "{indent}{dst_var} = ((FaroUnit){{0}});");
            Ok((Ty::Prim(PrimTy::Unit), false, Ty::Prim(PrimTy::Unit)))
        }
        ("Io", "exit") => {
            let code = c_args.first().ok_or("Io.exit missing code")?;
            let _ = writeln!(out, "{indent}faro_io_exit((int32_t)({code}));");
            let ret_ty = expected_ret_ty.cloned().unwrap_or(Ty::Prim(PrimTy::Unit));
            Ok((ret_ty, false, Ty::Prim(PrimTy::Unit)))
        }
        _ => Err(format!(
            "unsupported hosted capability operation `{cap_name}.{op_name}`"
        )),
    }
}

fn lower_hosted_os_cap_op(
    ctx: &mut FnEmitCtx<'_, '_>,
    cap_name: &str,
    op_name: &str,
    args: &[faro_mir::MirArg],
    call_span: &Span,
    out: &mut String,
) -> Result<PreparedCall, String> {
    let param_specs = builtin_cap_op_param_specs(cap_name, op_name);
    let c_args = lower_call_args_for_modes(ctx, args, &param_specs, call_span, out)?;
    match (cap_name, op_name) {
        ("Fs", "exists") => Ok(PreparedCall {
            call_expr: format!(
                "faro_fs_exists({})",
                c_args.first().ok_or("Fs.exists missing path")?
            ),
            ret_ty: Ty::Prim(PrimTy::Bool),
            is_fallible: false,
            err_ty: Ty::Prim(PrimTy::Unit),
        }),
        ("Fs", "is_dir") => Ok(PreparedCall {
            call_expr: format!(
                "faro_fs_is_dir({})",
                c_args.first().ok_or("Fs.is_dir missing path")?
            ),
            ret_ty: Ty::Prim(PrimTy::Bool),
            is_fallible: false,
            err_ty: Ty::Prim(PrimTy::Unit),
        }),
        ("Env", "args") => Ok(PreparedCall {
            call_expr: "faro_env_args()".to_string(),
            ret_ty: Ty::Named {
                name: "Vec".into(),
                args: vec![Ty::Prim(PrimTy::String)],
            },
            is_fallible: false,
            err_ty: Ty::Prim(PrimTy::Unit),
        }),
        ("Io", "print") => {
            let s = c_args.first().ok_or("Io.print missing s")?;
            let _ = writeln!(out, "    faro_io_print({s});");
            Ok(PreparedCall {
                call_expr: "((FaroUnit){0})".to_string(),
                ret_ty: Ty::Prim(PrimTy::Unit),
                is_fallible: false,
                err_ty: Ty::Prim(PrimTy::Unit),
            })
        }
        ("Io", "eprint") => {
            let s = c_args.first().ok_or("Io.eprint missing s")?;
            let _ = writeln!(out, "    faro_io_eprint({s});");
            Ok(PreparedCall {
                call_expr: "((FaroUnit){0})".to_string(),
                ret_ty: Ty::Prim(PrimTy::Unit),
                is_fallible: false,
                err_ty: Ty::Prim(PrimTy::Unit),
            })
        }
        ("Io", "exit") => {
            let code = c_args.first().ok_or("Io.exit missing code")?;
            let _ = writeln!(out, "    faro_io_exit((int32_t)({code}));");
            Ok(PreparedCall {
                call_expr: "((FaroUnit){0})".to_string(),
                ret_ty: Ty::Prim(PrimTy::Unit),
                is_fallible: false,
                err_ty: Ty::Prim(PrimTy::Unit),
            })
        }
        _ => {
            let io_err = Ty::Named {
                name: "IoErr".into(),
                args: Vec::new(),
            };
            let ret_ty = match (cap_name, op_name) {
                ("Fs", "read_to_string") => Ty::Named {
                    name: "Result".into(),
                    args: vec![Ty::Prim(PrimTy::String), io_err],
                },
                ("Fs", "write") => Ty::Named {
                    name: "Result".into(),
                    args: vec![Ty::Prim(PrimTy::Unit), io_err],
                },
                ("Env", "var") => Ty::Named {
                    name: "Option".into(),
                    args: vec![Ty::Prim(PrimTy::String)],
                },
                ("Process", "exec") => Ty::Named {
                    name: "Result".into(),
                    args: vec![
                        Ty::Named {
                            name: "ProcessOutput".into(),
                            args: Vec::new(),
                        },
                        io_err,
                    ],
                },
                _ => {
                    return Err(format!(
                        "unsupported hosted capability operation `{cap_name}.{op_name}`"
                    ));
                }
            };
            let ret_c = c_ty_str(ctx.types, &ret_ty)?;
            let tmp = ctx.next_tmp("os_cap");
            let _ = writeln!(out, "    {ret_c} {tmp} = {{0}};");
            let (_, is_fallible, err_ty) = emit_hosted_os_cap_call_from_c_args(
                ctx, cap_name, op_name, &c_args, &tmp, None, out, "    ",
            )?;
            Ok(PreparedCall {
                call_expr: tmp,
                ret_ty,
                is_fallible,
                err_ty,
            })
        }
    }
}

fn lower_call_args_for_modes(
    ctx: &mut FnEmitCtx<'_, '_>,
    args: &[faro_mir::MirArg],
    param_specs: &[(ParamMode, Option<Ty>)],
    call_span: &Span,
    out: &mut String,
) -> Result<Vec<String>, String> {
    let mut c_args = Vec::with_capacity(args.len());
    for (idx, arg) in args.iter().enumerate() {
        let (expected_inout, expected_ty) = match param_specs.get(idx) {
            Some((m, t)) => (*m == ParamMode::Inout, t.as_ref()),
            None => (false, None),
        };
        if let Some(inout_place) = &arg.inout_place {
            let (p_expr, _) = ctx.lower_place_expr_cur_mut(inout_place, call_span, out, "    ")?;
            c_args.push(format!("(&({p_expr}))"));
        } else if expected_inout {
            let arg_expr =
                ctx.lower_operand_expr_cur(&arg.operand, expected_ty, call_span, out, "    ")?;
            let arg_ty = ctx.resolve_operand_ty_cur(&arg.operand)?;
            let c_arg_ty = c_ty_str(ctx.types, &arg_ty)?;
            let tmp_inout = ctx.next_tmp("inout");
            let _ = writeln!(out, "    {c_arg_ty} {tmp_inout} = {arg_expr};");
            c_args.push(format!("(&{tmp_inout})"));
        } else {
            let arg_expr =
                ctx.lower_operand_expr_cur(&arg.operand, expected_ty, call_span, out, "    ")?;
            c_args.push(arg_expr);
        }
    }
    Ok(c_args)
}

#[allow(clippy::too_many_arguments)]
fn store_result_with_coercion(
    ctx: &mut FnEmitCtx<'_, '_>,
    call_res: &str,
    call_ret_ty: &Ty,
    call_err_ty: &Ty,
    dst_expr: &str,
    dst_ty: &Ty,
    out: &mut String,
    indent: &str,
) -> Result<(), String> {
    let call_ret_c = c_ty_str(ctx.types, call_ret_ty)?;
    let dst_c = c_ty_str(ctx.types, dst_ty)?;
    if call_ret_c == dst_c {
        let _ = writeln!(out, "{indent}{dst_expr} = {call_res};");
        return Ok(());
    }
    let dst_err_ty = match dst_ty {
        Ty::Named { name, args } if name == "Result" && args.len() >= 2 => args[1].clone(),
        _ => Ty::Prim(PrimTy::Unit),
    };
    let coerced_err = coerce_err_expr(ctx, &format!("{call_res}.u.err"), call_err_ty, &dst_err_ty)?;
    let tmp = ctx.next_tmp("widen_res");
    let _ = writeln!(out, "{indent}{dst_c} {tmp} = {{0}};");
    let _ = writeln!(out, "{indent}{tmp}.is_ok = {call_res}.is_ok;");
    let _ = writeln!(out, "{indent}if ({call_res}.is_ok) {{");
    let _ = writeln!(out, "{indent}    {tmp}.u.ok = {call_res}.u.ok;");
    let _ = writeln!(out, "{indent}}} else {{");
    let _ = writeln!(out, "{indent}    {tmp}.u.err = {coerced_err};");
    let _ = writeln!(out, "{indent}}}");
    let _ = writeln!(out, "{indent}{dst_expr} = {tmp};");
    Ok(())
}

fn collect_drop_old_ops(
    ctx: &mut FnEmitCtx<'_, '_>,
    ops: &[RcOp],
    dst: &Place,
    dst_expr: &str,
    span: &Span,
    out: &mut String,
    indent: &str,
) -> Result<Vec<(String, Ty)>, String> {
    let mut saved_olds = Vec::new();
    for op in ops {
        match op {
            RcOp::DropOld(old_local) => {
                let old_ty = ctx.local_ty_cur(*old_local)?;
                if ctx.types.drop_fn_name(&old_ty).is_some() {
                    let c_ty = c_ty_str(ctx.types, &old_ty)?;
                    let old_var = ctx.next_tmp("old");
                    let lv = ctx.local_lvalue_cur(*old_local);
                    let _ = writeln!(out, "{indent}{c_ty} {old_var} = {lv};");
                    saved_olds.push((old_var, old_ty));
                }
            }
            RcOp::DropOldPlace(old_place) => {
                let old_expr = if old_place == dst && !ctx.cur_error_side.contains(&old_place.local)
                {
                    dst_expr.to_string()
                } else {
                    ctx.lower_place_expr_cur(old_place, span, out, indent)?.0
                };
                let old_ty = ctx.resolve_place_ty_cur(old_place)?;
                if ctx.types.drop_fn_name(&old_ty).is_some() {
                    let c_ty = c_ty_str(ctx.types, &old_ty)?;
                    let old_var = ctx.next_tmp("old");
                    let _ = writeln!(out, "{indent}{c_ty} {old_var} = {old_expr};");
                    saved_olds.push((old_var, old_ty));
                }
            }
            _ => {}
        }
    }
    Ok(saved_olds)
}

fn emit_drop_saved_olds(
    ctx: &FnEmitCtx<'_, '_>,
    saved_olds: &[(String, Ty)],
    out: &mut String,
    indent: &str,
) {
    for (old_var, old_ty) in saved_olds {
        if let Some(drop_fn) = ctx.types.drop_fn_name(old_ty) {
            let _ = writeln!(out, "{indent}{drop_fn}({old_var});");
        }
    }
}

fn store_projected_call_result<F>(
    ctx: &mut FnEmitCtx<'_, '_>,
    block_plan: Option<&BlockRcPlan>,
    dst: &Place,
    call_span: &Span,
    out: &mut String,
    indent: &str,
    emit_store: F,
) -> Result<(), String>
where
    F: FnOnce(&mut FnEmitCtx<'_, '_>, &str, &Ty, &mut String, &str) -> Result<(), String>,
{
    if let Some(ops) = block_plan.map(|p| &p.before_term) {
        for op in ops {
            if matches!(op, RcOp::DropPlace(_)) {
                ctx.emit_rc_op(op, call_span, out, indent)?;
            }
        }
    }
    let (dst_expr, dst_ty) = ctx.lower_place_expr_normal_mut(dst, call_span, out, indent)?;
    let saved_olds = if let Some(ops) = block_plan.map(|p| &p.before_term) {
        collect_drop_old_ops(ctx, ops, dst, &dst_expr, call_span, out, indent)?
    } else {
        Vec::new()
    };
    emit_store(ctx, &dst_expr, &dst_ty, out, indent)?;
    emit_drop_saved_olds(ctx, &saved_olds, out, indent);
    Ok(())
}

fn emit_terminator(
    ctx: &mut FnEmitCtx<'_, '_>,
    term: &Terminator,
    block_plan: Option<&BlockRcPlan>,
    out: &mut String,
) -> Result<(), String> {
    let span = &ctx.func.span.clone();
    let emit_simple_before_term =
        |ctx: &mut FnEmitCtx<'_, '_>, out: &mut String| -> Result<(), String> {
            if let Some(ops) = block_plan.map(|p| &p.before_term) {
                for op in ops {
                    ctx.emit_rc_op(op, span, out, "    ")?;
                }
            }
            Ok(())
        };

    match term {
        Terminator::Goto(target) => {
            emit_simple_before_term(ctx, out)?;
            let edge_err = ctx.cur_error_side.clone();
            ctx.emit_edge_drops(block_plan, *target, &edge_err, out, "    ")?;
            ctx.emit_decreases_resets_for_edge(ctx.cur_bb, *target, out, "    ");
            let _ = writeln!(out, "    goto bb{};", target.0);
        }
        Terminator::Branch {
            cond,
            then_bb,
            else_bb,
        } => {
            emit_simple_before_term(ctx, out)?;
            let cond_expr = ctx.lower_operand_expr_cur(cond, None, span, out, "    ")?;
            let edge_err = ctx.cur_error_side.clone();
            let _ = writeln!(out, "    if ({cond_expr}) {{");
            ctx.emit_edge_drops(block_plan, *then_bb, &edge_err, out, "        ")?;
            ctx.emit_decreases_resets_for_edge(ctx.cur_bb, *then_bb, out, "        ");
            let _ = writeln!(out, "        goto bb{};", then_bb.0);
            let _ = writeln!(out, "    }} else {{");
            ctx.emit_edge_drops(block_plan, *else_bb, &edge_err, out, "        ")?;
            ctx.emit_decreases_resets_for_edge(ctx.cur_bb, *else_bb, out, "        ");
            let _ = writeln!(out, "        goto bb{};", else_bb.0);
            let _ = writeln!(out, "    }}");
        }
        Terminator::Return(op) => {
            emit_simple_before_term(ctx, out)?;
            let fn_ret_ty = ctx.type_info.fn_c_ret_ty(ctx.func);
            let ret_c = c_ty_str(ctx.types, &fn_ret_ty)?;
            let op_ty = ctx.resolve_operand_ty_cur(op)?;
            let expected_ret = if ctx.func.is_fallible && is_result_ty(&op_ty) {
                Some(&fn_ret_ty)
            } else {
                Some(&ctx.func.ret_ty)
            };
            let ret_expr = ctx.lower_operand_expr_cur(op, expected_ret, span, out, "    ")?;
            let ret_var = ctx.next_tmp("ret");
            let (ensure_val_expr, ensure_val_ty) = if ctx.func.is_fallible && !is_result_ty(&op_ty)
            {
                let ok_c = c_ty_str(ctx.types, &ctx.func.ret_ty)?;
                let ok_var = ctx.next_tmp("ok");
                let _ = writeln!(out, "    {ok_c} {ok_var} = {ret_expr};");
                let _ = writeln!(out, "    {ret_c} {ret_var} = {{0}};");
                let _ = writeln!(out, "    {ret_var}.is_ok = true;");
                let _ = writeln!(out, "    {ret_var}.u.ok = {ok_var};");
                (ok_var, ctx.func.ret_ty.clone())
            } else {
                let _ = writeln!(out, "    {ret_c} {ret_var} = {ret_expr};");
                if ctx.func.is_fallible && !is_result_ty(&ctx.func.ret_ty) {
                    (format!("{ret_var}.u.ok"), ctx.func.ret_ty.clone())
                } else {
                    (ret_var.clone(), fn_ret_ty.clone())
                }
            };
            if ctx.contract_mode == ContractMode::All && !ctx.func.ensures.is_empty() {
                let ensures = ctx.func.ensures.clone();
                let pass_old = ctx.old_ctx_plan.owners.contains(&ctx.func.id);
                emit_contract_clause_checks(
                    ctx,
                    &ensures,
                    "ensure",
                    Some((&ensure_val_expr, &ensure_val_ty)),
                    pass_old,
                    out,
                    "    ",
                )?;
            }
            emit_old_ctx_drops(ctx, out, "    ");
            emit_cap_exit_cleanup(ctx, out, "    ");
            if let Some(after_drops) = block_plan.map(|p| &p.after_term_drops) {
                for &local in after_drops {
                    let ty = ctx.local_ty_cur(local)?;
                    if let Some(drop_fn) = ctx.types.drop_fn_name(&ty) {
                        let lv = ctx.local_lvalue_cur(local);
                        let _ = writeln!(out, "    {drop_fn}({lv});");
                    }
                }
            }
            emit_rc_slice_buf_drops(ctx, out, "    ")?;
            if fn_returns_c_void(ctx.func) {
                let _ = writeln!(out, "    (void){ret_var};");
                if matches!(ctx.func.ret_ty, Ty::Prim(PrimTy::Never)) {
                    out.push_str("    for (;;) {}\n");
                } else {
                    out.push_str("    return;\n");
                }
            } else {
                let _ = writeln!(out, "    return {ret_var};");
            }
        }
        Terminator::Fail(op) => {
            emit_simple_before_term(ctx, out)?;
            let fn_ret_ty = ctx.type_info.fn_c_ret_ty(ctx.func);
            let ret_c = c_ty_str(ctx.types, &fn_ret_ty)?;
            let target_err_ty = match &fn_ret_ty {
                Ty::Named { name, args } if name == "Result" && args.len() >= 2 => args[1].clone(),
                _ => ctx
                    .type_info
                    .fn_err_tys
                    .get(&ctx.func.id)
                    .cloned()
                    .unwrap_or(Ty::Prim(PrimTy::Unit)),
            };
            let op_ty = ctx.resolve_operand_ty_cur(op)?;
            let err_expr =
                ctx.lower_operand_expr_cur(op, Some(&target_err_ty), span, out, "    ")?;
            let coerced = coerce_err_expr(ctx, &err_expr, &op_ty, &target_err_ty)?;
            let err_c = c_ty_str(ctx.types, &target_err_ty)?;
            let err_var = ctx.next_tmp("err");
            let res_var = ctx.next_tmp("fail_res");
            let _ = writeln!(out, "    {err_c} {err_var} = {coerced};");
            let _ = writeln!(out, "    {ret_c} {res_var} = {{0}};");
            let _ = writeln!(out, "    {res_var}.is_ok = false;");
            let _ = writeln!(out, "    {res_var}.u.err = {err_var};");
            if ctx.contract_mode == ContractMode::All && !ctx.func.onfails.is_empty() {
                let onfails = ctx.func.onfails.clone();
                let pass_old = ctx.old_ctx_plan.owners.contains(&ctx.func.id);
                emit_contract_clause_checks(
                    ctx,
                    &onfails,
                    "onfail",
                    Some((&err_var, &target_err_ty)),
                    pass_old,
                    out,
                    "    ",
                )?;
            }
            emit_old_ctx_drops(ctx, out, "    ");
            emit_cap_exit_cleanup(ctx, out, "    ");
            if let Some(after_drops) = block_plan.map(|p| &p.after_term_drops) {
                for &local in after_drops {
                    let ty = ctx.local_ty_cur(local)?;
                    if let Some(drop_fn) = ctx.types.drop_fn_name(&ty) {
                        let lv = ctx.local_lvalue_cur(local);
                        let _ = writeln!(out, "    {drop_fn}({lv});");
                    }
                }
            }
            emit_rc_slice_buf_drops(ctx, out, "    ")?;
            let _ = writeln!(out, "    return {res_var};");
        }
        Terminator::Call {
            callee,
            args,
            dst,
            next_bb,
            unwind_fail_bb,
            span: call_span,
        } => {
            let has_proj = !dst.projections.is_empty();

            // 1. Run non-DropOld ops from before_term (deferring DropPlace for projected dst
            //    until the overwrite/Ok path so CoW detach and fallible failure paths stay sound).
            if let Some(ops) = block_plan.map(|p| &p.before_term) {
                for op in ops {
                    match op {
                        RcOp::DropOld(_) | RcOp::DropOldPlace(_) => {}
                        RcOp::DropPlace(_) if has_proj => {}
                        RcOp::Drop(l)
                            if unwind_fail_bb.is_some() && !has_proj && *l == dst.local =>
                        {
                            ctx.emit_rc_op(op, call_span, out, "    ")?;
                            let l_ty = ctx.local_ty_cur(*l)?;
                            let l_c = c_ty_str(ctx.types, &l_ty)?;
                            let zero = zero_init_for_ty(ctx.program, ctx.types, &l_ty)?;
                            let lv = ctx.local_lvalue_cur(*l);
                            let _ = writeln!(out, "    {lv} = ({l_c}){zero};");
                        }
                        _ => ctx.emit_rc_op(op, call_span, out, "    ")?,
                    }
                }
            }

            // 2. For unprojected dst, resolve dst place and save DropOld before the call;
            //    for projected dst, defer lower_place_expr_normal_mut(dst) until after the call.
            let (dst_expr, dst_ty, saved_olds, call_dst_expr) = if has_proj {
                let dst_base_ty = ctx.local_ty(dst.local)?.clone();
                let dst_ty = ctx.step_place_ty(dst_base_ty, &dst.projections)?;
                let call_dst = if matches!(callee, MirCallee::Builtin { .. }) {
                    let c_ty = c_ty_str(ctx.types, &dst_ty)?;
                    let zero = zero_init_for_ty(ctx.program, ctx.types, &dst_ty)?;
                    let tmp = ctx.next_tmp("call_dst");
                    let _ = writeln!(out, "    {c_ty} {tmp} = {zero};");
                    tmp
                } else {
                    String::new()
                };
                (String::new(), dst_ty, Vec::new(), call_dst)
            } else {
                let (dst_expr, dst_ty) =
                    ctx.lower_place_expr_normal_mut(dst, call_span, out, "    ")?;
                let saved_olds = if let Some(ops) = block_plan.map(|p| &p.before_term) {
                    collect_drop_old_ops(ctx, ops, dst, &dst_expr, call_span, out, "    ")?
                } else {
                    Vec::new()
                };
                (dst_expr.clone(), dst_ty, saved_olds, dst_expr)
            };

            // 3. Prepare call invocation (Fn, Indirect, Builtin, or CapOp).
            let prepared: Option<PreparedCall> = match callee {
                MirCallee::Fn(fn_id) => {
                    let callee_fn = ctx
                        .program
                        .get_fn(*fn_id)
                        .ok_or_else(|| format!("missing callee {fn_id}"))?;
                    let c_fn = ctx
                        .fn_names
                        .get(fn_id)
                        .ok_or_else(|| format!("missing mangled name for {fn_id}"))?
                        .clone();
                    let param_specs: Vec<(ParamMode, Option<Ty>)> = callee_fn
                        .params
                        .iter()
                        .map(|p| (p.mode, Some(p.ty.clone())))
                        .collect();
                    let mut c_args =
                        lower_call_args_for_modes(ctx, args, &param_specs, call_span, out)?;
                    if ctx.fn_uses_caps(*fn_id) {
                        c_args.push("faro_caps".to_string());
                    }
                    if fn_returns_c_void(callee_fn) {
                        let _ = writeln!(out, "    {c_fn}({});", c_args.join(", "));
                        Some(PreparedCall {
                            call_expr: "((FaroUnit){0})".to_string(),
                            ret_ty: Ty::Prim(PrimTy::Unit),
                            is_fallible: false,
                            err_ty: Ty::Prim(PrimTy::Unit),
                        })
                    } else {
                        let ret_ty = ctx.type_info.fn_c_ret_ty(callee_fn);
                        let err_ty = match &ret_ty {
                            Ty::Named { name, args } if name == "Result" && args.len() >= 2 => {
                                args[1].clone()
                            }
                            _ => Ty::Prim(PrimTy::Unit),
                        };
                        Some(PreparedCall {
                            call_expr: format!("{c_fn}({})", c_args.join(", ")),
                            ret_ty,
                            is_fallible: callee_fn.is_fallible,
                            err_ty,
                        })
                    }
                }
                MirCallee::Indirect(op) => {
                    let (params, ret_ty, is_fallible) =
                        if let Operand::Const(MirConst::FnRef(cid)) = op {
                            let cf = ctx
                                .program
                                .get_fn(*cid)
                                .ok_or_else(|| format!("invalid fn ref {cid}"))?;
                            let params: Vec<(ParamMode, Ty)> =
                                cf.params.iter().map(|p| (p.mode, p.ty.clone())).collect();
                            let ret_ty = ctx.type_info.fn_c_ret_ty(cf);
                            (params, ret_ty, cf.is_fallible)
                        } else {
                            let callee_ty = normalize_ty(&ctx.resolve_operand_ty_cur(op)?);
                            let Ty::Fn { params, ret, .. } = callee_ty else {
                                return Err(format!(
                                    "indirect callee must have function type, got `{}`",
                                    callee_ty.display()
                                ));
                            };
                            let ret_ty = ret_ty_for_fn_ty(&ret);
                            let is_fallible = !ret.errors.is_empty();
                            (params, ret_ty, is_fallible)
                        };
                    let param_specs: Vec<(ParamMode, Option<Ty>)> =
                        params.iter().map(|(m, t)| (*m, Some(t.clone()))).collect();
                    let c_args =
                        lower_call_args_for_modes(ctx, args, &param_specs, call_span, out)?;
                    let cl_expr = ctx.lower_operand_expr_cur(op, None, call_span, out, "    ")?;
                    let cl_var = ctx.next_tmp("cl");
                    let _ = writeln!(out, "    FaroClosure {cl_var} = {cl_expr};");
                    let ret_c = c_ty_str(ctx.types, &ret_ty)?;
                    let mut ptr_params = vec!["void *".to_string()];
                    for (mode, pty) in &params {
                        let p_c = c_ty_str(ctx.types, pty)?;
                        if *mode == ParamMode::Inout {
                            ptr_params.push(format!("{p_c} *"));
                        } else {
                            ptr_params.push(p_c);
                        }
                    }
                    if !ctx.cap_analysis.caps.is_empty() {
                        ptr_params.push("FaroCapCtx *".to_string());
                    }
                    let fn_ptr_ty = format!("{ret_c} (*)({})", ptr_params.join(", "));
                    let mut full_args = vec![format!("{cl_var}.env")];
                    full_args.extend(c_args);
                    if !ctx.cap_analysis.caps.is_empty() {
                        full_args.push(
                            if ctx.cap_analysis.cap_using_fns.contains(&ctx.func.id) {
                                "faro_caps"
                            } else {
                                "NULL"
                            }
                            .to_string(),
                        );
                    }
                    let err_ty = match &ret_ty {
                        Ty::Named { name, args } if name == "Result" && args.len() >= 2 => {
                            args[1].clone()
                        }
                        _ => Ty::Prim(PrimTy::Unit),
                    };
                    Some(PreparedCall {
                        call_expr: format!(
                            "(({fn_ptr_ty})({cl_var}.fn_ptr))({})",
                            full_args.join(", ")
                        ),
                        ret_ty,
                        is_fallible,
                        err_ty,
                    })
                }
                MirCallee::Builtin { target, method } => crate::builtins::lower_builtin_call(
                    ctx,
                    target,
                    method,
                    args,
                    &call_dst_expr,
                    &dst_ty,
                    call_span,
                    out,
                )?,
                MirCallee::CapOp { cap_name, op_name } if cap_name == "Hardware" => {
                    match op_name.as_str() {
                        "map" => {
                            let addr_arg =
                                args.first().ok_or("Hardware.map missing addr argument")?;
                            let addr_expr = ctx.lower_operand_expr_cur(
                                &addr_arg.operand,
                                None,
                                call_span,
                                out,
                                "    ",
                            )?;
                            let dst_c = c_ty_str(ctx.types, &dst_ty)?;
                            Some(PreparedCall {
                                call_expr: format!("(({dst_c})(uintptr_t)({addr_expr}))"),
                                ret_ty: dst_ty.clone(),
                                is_fallible: false,
                                err_ty: Ty::Prim(PrimTy::Unit),
                            })
                        }
                        "asm" => {
                            let instr_arg = args
                                .first()
                                .ok_or("Hardware.asm missing instruction argument")?;
                            let instr = match &instr_arg.operand {
                                Operand::Const(MirConst::Str(s)) => s.clone(),
                                Operand::Copy(p) | Operand::Move(p) if p.projections.is_empty() => {
                                    ctx.cur_const_strs.get(&p.local).cloned().ok_or_else(|| {
                                        "Hardware.asm requires a compile-time string literal"
                                            .to_string()
                                    })?
                                }
                                _ => {
                                    return Err(
                                        "Hardware.asm requires a compile-time string literal"
                                            .to_string(),
                                    );
                                }
                            };
                            let instr_lit = c_string_literal(&instr);
                            let _ = writeln!(out, "    __asm__ volatile({instr_lit});");
                            Some(PreparedCall {
                                call_expr: "((FaroUnit){0})".to_string(),
                                ret_ty: Ty::Prim(PrimTy::Unit),
                                is_fallible: false,
                                err_ty: Ty::Prim(PrimTy::Unit),
                            })
                        }
                        _ => {
                            return Err(format!(
                                "unsupported Hardware capability operation `Hardware.{op_name}`"
                            ));
                        }
                    }
                }
                MirCallee::CapOp { cap_name, op_name } => {
                    let file_lit = c_string_literal(&call_span.file);
                    let offset = call_span.start as u32;
                    let is_os_cap = is_hosted_os_cap(cap_name);
                    if is_os_cap && ctx.freestanding {
                        return Err(format!(
                            "capability `{cap_name}.{op_name}` requires a hosted runtime and is not available in freestanding mode"
                        ));
                    }
                    let emit_unbound_trap = |out: &mut String| {
                        let msg_lit =
                            c_string_literal(&format!("unbound capability `{cap_name}.{op_name}`"));
                        let _ = writeln!(
                            out,
                            "    faro_trap(\"unbound_cap\", {msg_lit}, {file_lit}, {offset}u);"
                        );
                        let _ = writeln!(out, "    goto bb{};", next_bb.0);
                        if let Some(fb) = unwind_fail_bb {
                            let _ = writeln!(out, "    if (0) {{ goto bb{}; }}", fb.0);
                        }
                    };

                    match ctx.cap_analysis.caps.get(cap_name) {
                        Some(CapDispatchMode::Devirtualized { ops, .. }) => {
                            if let Some(&op_fn_id) = ops.get(op_name) {
                                let op_fn = ctx
                                    .program
                                    .get_fn(op_fn_id)
                                    .ok_or_else(|| format!("missing cap op fn {op_fn_id}"))?;
                                let c_fn = ctx
                                    .fn_names
                                    .get(&op_fn_id)
                                    .ok_or_else(|| format!("missing mangled name for {op_fn_id}"))?
                                    .clone();
                                let has_self =
                                    op_fn.params.first().is_some_and(|p| p.name == "self");
                                let offset_p = usize::from(has_self);
                                let param_specs: Vec<(ParamMode, Option<Ty>)> = op_fn.params
                                    [offset_p..]
                                    .iter()
                                    .map(|p| (p.mode, Some(p.ty.clone())))
                                    .collect();
                                let c_args = lower_call_args_for_modes(
                                    ctx,
                                    args,
                                    &param_specs,
                                    call_span,
                                    out,
                                )?;
                                let cap_c = mangle_ident(cap_name);
                                let mut full_args = Vec::with_capacity(1 + c_args.len() + 1);
                                if has_self {
                                    let self_p = &op_fn.params[0];
                                    let self_arg = match self_p.mode {
                                        ParamMode::Inout => {
                                            format!("faro_caps->cap_{cap_c}->self")
                                        }
                                        ParamMode::Borrow => {
                                            format!("(*(faro_caps->cap_{cap_c}->self))")
                                        }
                                        ParamMode::Take => {
                                            if let Some(dup_fn) = ctx.types.dup_fn_name(&self_p.ty)
                                            {
                                                format!("{dup_fn}(*(faro_caps->cap_{cap_c}->self))")
                                            } else {
                                                format!("(*(faro_caps->cap_{cap_c}->self))")
                                            }
                                        }
                                    };
                                    full_args.push(self_arg);
                                }
                                full_args.extend(c_args.iter().cloned());
                                if ctx.fn_uses_caps(op_fn_id) {
                                    full_args.push("faro_caps".to_string());
                                }
                                let direct_call = format!("{c_fn}({})", full_args.join(", "));
                                let ret_ty = ctx.type_info.fn_c_ret_ty(op_fn);
                                let err_ty = match &ret_ty {
                                    Ty::Named { name, args }
                                        if name == "Result" && args.len() >= 2 =>
                                    {
                                        args[1].clone()
                                    }
                                    _ => Ty::Prim(PrimTy::Unit),
                                };
                                if cap_name == "Clock"
                                    && op_name == "now"
                                    && args.is_empty()
                                    && !op_fn.is_fallible
                                {
                                    Some(PreparedCall {
                                        call_expr: format!(
                                            "((faro_caps != NULL && faro_caps->cap_{cap_c} != NULL) ? {direct_call} : UINT64_C(1000))"
                                        ),
                                        ret_ty,
                                        is_fallible: op_fn.is_fallible,
                                        err_ty,
                                    })
                                } else if is_os_cap {
                                    let tmp = ctx.next_tmp("os_cap");
                                    let ret_c = c_ty_str(ctx.types, &ret_ty)?;
                                    let zero = zero_init_for_ty(ctx.program, ctx.types, &ret_ty)?;
                                    let _ = writeln!(out, "    {ret_c} {tmp} = {zero};");
                                    let _ = writeln!(
                                        out,
                                        "    if (faro_caps != NULL && faro_caps->cap_{cap_c} != NULL) {{"
                                    );
                                    if fn_returns_c_void(op_fn) {
                                        let _ = writeln!(out, "        {direct_call};");
                                    } else {
                                        let _ = writeln!(out, "        {tmp} = {direct_call};");
                                    }
                                    let _ = writeln!(out, "    }} else {{");
                                    let (_, hosted_fallible, hosted_err_ty) =
                                        emit_hosted_os_cap_call_from_c_args(
                                            ctx,
                                            cap_name,
                                            op_name,
                                            &c_args,
                                            &tmp,
                                            Some(&ret_ty),
                                            out,
                                            "        ",
                                        )?;
                                    let _ = writeln!(out, "    }}");
                                    Some(PreparedCall {
                                        call_expr: tmp,
                                        ret_ty,
                                        is_fallible: op_fn.is_fallible || hosted_fallible,
                                        err_ty: if op_fn.is_fallible {
                                            err_ty
                                        } else {
                                            hosted_err_ty
                                        },
                                    })
                                } else {
                                    let msg_lit = c_string_literal(&format!(
                                        "unbound capability `{cap_name}.{op_name}`"
                                    ));
                                    let _ = writeln!(
                                        out,
                                        "    if (faro_caps == NULL || faro_caps->cap_{cap_c} == NULL) {{\n\
                                         \x20       faro_trap(\"unbound_cap\", {msg_lit}, {file_lit}, {offset}u);\n\
                                         \x20   }}"
                                    );
                                    Some(PreparedCall {
                                        call_expr: direct_call,
                                        ret_ty,
                                        is_fallible: op_fn.is_fallible,
                                        err_ty,
                                    })
                                }
                            } else if cap_name == "Clock" && op_name == "now" && args.is_empty() {
                                Some(PreparedCall {
                                    call_expr: "UINT64_C(1000)".to_string(),
                                    ret_ty: Ty::Prim(PrimTy::U64),
                                    is_fallible: false,
                                    err_ty: Ty::Prim(PrimTy::Unit),
                                })
                            } else if is_os_cap {
                                Some(lower_hosted_os_cap_op(
                                    ctx, cap_name, op_name, args, call_span, out,
                                )?)
                            } else {
                                emit_unbound_trap(out);
                                return Ok(());
                            }
                        }
                        Some(CapDispatchMode::Dynamic) => {
                            let vop = ctx
                                .dynamic_ops
                                .get(cap_name)
                                .and_then(|v| v.iter().find(|o| o.op_name == *op_name))
                                .cloned();
                            if let Some(vop) = vop {
                                let param_specs: Vec<(ParamMode, Option<Ty>)> = vop
                                    .params
                                    .iter()
                                    .map(|(m, t)| (*m, Some(t.clone())))
                                    .collect();
                                let c_args = lower_call_args_for_modes(
                                    ctx,
                                    args,
                                    &param_specs,
                                    call_span,
                                    out,
                                )?;
                                let cap_c = mangle_ident(cap_name);
                                let mut full_args = vec![format!("faro_caps->cap_{cap_c}->self")];
                                full_args.extend(c_args.iter().cloned());
                                if vop.needs_caps {
                                    full_args.push("faro_caps".to_string());
                                }
                                let vcall = format!(
                                    "faro_caps->cap_{cap_c}->vtable->{}({})",
                                    vop.field_name,
                                    full_args.join(", ")
                                );
                                let err_ty = match &vop.ret_ty {
                                    Ty::Named { name, args }
                                        if name == "Result" && args.len() >= 2 =>
                                    {
                                        args[1].clone()
                                    }
                                    _ => Ty::Prim(PrimTy::Unit),
                                };
                                if cap_name == "Clock"
                                    && op_name == "now"
                                    && args.is_empty()
                                    && !vop.is_fallible
                                {
                                    Some(PreparedCall {
                                        call_expr: format!(
                                            "((faro_caps != NULL && faro_caps->cap_{cap_c} != NULL) ? {vcall} : UINT64_C(1000))"
                                        ),
                                        ret_ty: vop.ret_ty,
                                        is_fallible: vop.is_fallible,
                                        err_ty,
                                    })
                                } else if is_os_cap {
                                    let tmp = ctx.next_tmp("os_cap");
                                    let ret_c = c_ty_str(ctx.types, &vop.ret_ty)?;
                                    let zero =
                                        zero_init_for_ty(ctx.program, ctx.types, &vop.ret_ty)?;
                                    let _ = writeln!(out, "    {ret_c} {tmp} = {zero};");
                                    let _ = writeln!(
                                        out,
                                        "    if (faro_caps != NULL && faro_caps->cap_{cap_c} != NULL) {{"
                                    );
                                    let _ = writeln!(out, "        {tmp} = {vcall};");
                                    let _ = writeln!(out, "    }} else {{");
                                    let (_, hosted_fallible, hosted_err_ty) =
                                        emit_hosted_os_cap_call_from_c_args(
                                            ctx,
                                            cap_name,
                                            op_name,
                                            &c_args,
                                            &tmp,
                                            Some(&vop.ret_ty),
                                            out,
                                            "        ",
                                        )?;
                                    let _ = writeln!(out, "    }}");
                                    Some(PreparedCall {
                                        call_expr: tmp,
                                        ret_ty: vop.ret_ty,
                                        is_fallible: vop.is_fallible || hosted_fallible,
                                        err_ty: if vop.is_fallible {
                                            err_ty
                                        } else {
                                            hosted_err_ty
                                        },
                                    })
                                } else {
                                    let msg_lit = c_string_literal(&format!(
                                        "unbound capability `{cap_name}.{op_name}`"
                                    ));
                                    let _ = writeln!(
                                        out,
                                        "    if (faro_caps == NULL || faro_caps->cap_{cap_c} == NULL) {{\n\
                                         \x20       faro_trap(\"unbound_cap\", {msg_lit}, {file_lit}, {offset}u);\n\
                                         \x20   }}"
                                    );
                                    Some(PreparedCall {
                                        call_expr: vcall,
                                        ret_ty: vop.ret_ty,
                                        is_fallible: vop.is_fallible,
                                        err_ty,
                                    })
                                }
                            } else if cap_name == "Clock" && op_name == "now" && args.is_empty() {
                                Some(PreparedCall {
                                    call_expr: "UINT64_C(1000)".to_string(),
                                    ret_ty: Ty::Prim(PrimTy::U64),
                                    is_fallible: false,
                                    err_ty: Ty::Prim(PrimTy::Unit),
                                })
                            } else if is_os_cap {
                                Some(lower_hosted_os_cap_op(
                                    ctx, cap_name, op_name, args, call_span, out,
                                )?)
                            } else {
                                emit_unbound_trap(out);
                                return Ok(());
                            }
                        }
                        None => {
                            if cap_name == "Clock" && op_name == "now" && args.is_empty() {
                                Some(PreparedCall {
                                    call_expr: "UINT64_C(1000)".to_string(),
                                    ret_ty: Ty::Prim(PrimTy::U64),
                                    is_fallible: false,
                                    err_ty: Ty::Prim(PrimTy::Unit),
                                })
                            } else if is_os_cap {
                                Some(lower_hosted_os_cap_op(
                                    ctx, cap_name, op_name, args, call_span, out,
                                )?)
                            } else {
                                emit_unbound_trap(out);
                                return Ok(());
                            }
                        }
                    }
                }
            };

            let mut next_err_side = ctx.cur_error_side.clone();
            if !has_proj {
                next_err_side.remove(&dst.local);
            }

            if let Some(call) = prepared {
                let call_ret_c = c_ty_str(ctx.types, &call.ret_ty)?;
                let call_res = ctx.next_tmp("call");
                let _ = writeln!(out, "    {call_ret_c} {call_res} = {};", call.call_expr);

                if call.is_fallible {
                    if let Some(fb) = unwind_fail_bb {
                        let _ = writeln!(out, "    if ({call_res}.is_ok) {{");
                        if has_proj {
                            let call_ret_ty = call.ret_ty.clone();
                            let call_err_ty = call.err_ty.clone();
                            store_projected_call_result(
                                ctx,
                                block_plan,
                                dst,
                                call_span,
                                out,
                                "        ",
                                |ctx, p_dst_expr, p_dst_ty, out, indent| {
                                    if is_result_ty(p_dst_ty) {
                                        store_result_with_coercion(
                                            ctx,
                                            &call_res,
                                            &call_ret_ty,
                                            &call_err_ty,
                                            p_dst_expr,
                                            p_dst_ty,
                                            out,
                                            indent,
                                        )
                                    } else {
                                        let _ = writeln!(
                                            out,
                                            "{indent}{p_dst_expr} = {call_res}.u.ok;"
                                        );
                                        Ok(())
                                    }
                                },
                            )?;
                        } else {
                            if is_result_ty(&dst_ty) {
                                store_result_with_coercion(
                                    ctx,
                                    &call_res,
                                    &call.ret_ty,
                                    &call.err_ty,
                                    &dst_expr,
                                    &dst_ty,
                                    out,
                                    "        ",
                                )?;
                            } else {
                                let _ = writeln!(out, "        {dst_expr} = {call_res}.u.ok;");
                            }
                            emit_drop_saved_olds(ctx, &saved_olds, out, "        ");
                        }
                        ctx.emit_edge_drops(block_plan, *next_bb, &next_err_side, out, "        ")?;
                        ctx.emit_decreases_resets_for_edge(ctx.cur_bb, *next_bb, out, "        ");
                        let _ = writeln!(out, "        goto bb{};", next_bb.0);
                        let _ = writeln!(out, "    }} else {{");
                        let mut fail_err_side = ctx.cur_error_side.clone();
                        let mut consumed_err = false;
                        if !has_proj {
                            if ctx.types.drop_fn_name(&dst_ty).is_some() {
                                let dst_c = c_ty_str(ctx.types, &dst_ty)?;
                                let dst_zero = zero_init_for_ty(ctx.program, ctx.types, &dst_ty)?;
                                let _ = writeln!(out, "        {dst_expr} = ({dst_c}){dst_zero};");
                            }
                            emit_drop_saved_olds(ctx, &saved_olds, out, "        ");
                            if let Some(dual_err_ty) = ctx
                                .type_info
                                .call_dual_err_tys
                                .get(&(ctx.func.id, dst.local))
                                .cloned()
                            {
                                let coerced_err = coerce_err_expr(
                                    ctx,
                                    &format!("{call_res}.u.err"),
                                    &call.err_ty,
                                    &dual_err_ty,
                                )?;
                                let _ =
                                    writeln!(out, "        l_{}_err = {coerced_err};", dst.local.0);
                                fail_err_side.insert(dst.local);
                                consumed_err = true;
                            } else if is_result_ty(&dst_ty) {
                                store_result_with_coercion(
                                    ctx,
                                    &call_res,
                                    &call.ret_ty,
                                    &call.err_ty,
                                    &dst_expr,
                                    &dst_ty,
                                    out,
                                    "        ",
                                )?;
                                fail_err_side.remove(&dst.local);
                                consumed_err = true;
                            }
                        }
                        if !consumed_err {
                            if let Some(drop_fn) = ctx.types.drop_fn_name(&call.ret_ty) {
                                let _ = writeln!(out, "        {drop_fn}({call_res});");
                            }
                        }
                        ctx.emit_edge_drops(block_plan, *fb, &fail_err_side, out, "        ")?;
                        ctx.emit_decreases_resets_for_edge(ctx.cur_bb, *fb, out, "        ");
                        let _ = writeln!(out, "        goto bb{};", fb.0);
                        let _ = writeln!(out, "    }}");
                        return Ok(());
                    } else if is_result_ty(&dst_ty) {
                        if has_proj {
                            let call_ret_ty = call.ret_ty.clone();
                            let call_err_ty = call.err_ty.clone();
                            store_projected_call_result(
                                ctx,
                                block_plan,
                                dst,
                                call_span,
                                out,
                                "    ",
                                |ctx, p_dst_expr, p_dst_ty, out, indent| {
                                    store_result_with_coercion(
                                        ctx,
                                        &call_res,
                                        &call_ret_ty,
                                        &call_err_ty,
                                        p_dst_expr,
                                        p_dst_ty,
                                        out,
                                        indent,
                                    )
                                },
                            )?;
                        } else {
                            store_result_with_coercion(
                                ctx,
                                &call_res,
                                &call.ret_ty,
                                &call.err_ty,
                                &dst_expr,
                                &dst_ty,
                                out,
                                "    ",
                            )?;
                        }
                    } else if ctx.func.is_fallible {
                        let fn_ret_ty = ctx.type_info.fn_c_ret_ty(ctx.func);
                        let fn_ret_c = c_ty_str(ctx.types, &fn_ret_ty)?;
                        let target_err_ty = match &fn_ret_ty {
                            Ty::Named { name, args } if name == "Result" && args.len() >= 2 => {
                                args[1].clone()
                            }
                            _ => Ty::Prim(PrimTy::Unit),
                        };
                        let _ = writeln!(out, "    if (!{call_res}.is_ok) {{");
                        let coerced = coerce_err_expr(
                            ctx,
                            &format!("{call_res}.u.err"),
                            &call.err_ty,
                            &target_err_ty,
                        )?;
                        let err_c = c_ty_str(ctx.types, &target_err_ty)?;
                        let prop_err = ctx.next_tmp("prop_err");
                        let prop_res = ctx.next_tmp("prop_res");
                        let _ = writeln!(out, "        {err_c} {prop_err} = {coerced};");
                        let _ = writeln!(out, "        {fn_ret_c} {prop_res} = {{0}};");
                        let _ = writeln!(out, "        {prop_res}.is_ok = false;");
                        let _ = writeln!(out, "        {prop_res}.u.err = {prop_err};");
                        if ctx.contract_mode == ContractMode::All && !ctx.func.onfails.is_empty() {
                            let onfails = ctx.func.onfails.clone();
                            let pass_old = ctx.old_ctx_plan.owners.contains(&ctx.func.id);
                            emit_contract_clause_checks(
                                ctx,
                                &onfails,
                                "onfail",
                                Some((&prop_err, &target_err_ty)),
                                pass_old,
                                out,
                                "        ",
                            )?;
                        }
                        emit_old_ctx_drops(ctx, out, "        ");
                        emit_cap_exit_cleanup(ctx, out, "        ");
                        if !has_proj {
                            emit_drop_saved_olds(ctx, &saved_olds, out, "        ");
                        }
                        if let Some(prop_drops) = block_plan.map(|p| &p.auto_propagate_drops) {
                            for &local in prop_drops {
                                let ty = ctx.local_ty_cur(local)?;
                                if let Some(drop_fn) = ctx.types.drop_fn_name(&ty) {
                                    let lv = ctx.local_lvalue_cur(local);
                                    let _ = writeln!(out, "        {drop_fn}({lv});");
                                }
                            }
                        }
                        emit_rc_slice_buf_drops(ctx, out, "        ")?;
                        let _ = writeln!(out, "        return {prop_res};");
                        let _ = writeln!(out, "    }}");
                        if has_proj {
                            store_projected_call_result(
                                ctx,
                                block_plan,
                                dst,
                                call_span,
                                out,
                                "    ",
                                |_, p_dst_expr, _, out, indent| {
                                    let _ =
                                        writeln!(out, "{indent}{p_dst_expr} = {call_res}.u.ok;");
                                    Ok(())
                                },
                            )?;
                        } else {
                            let _ = writeln!(out, "    {dst_expr} = {call_res}.u.ok;");
                        }
                    } else {
                        let _ = writeln!(out, "    if (!{call_res}.is_ok) {{");
                        if let Some(drop_fn) = ctx.types.drop_fn_name(&call.ret_ty) {
                            let _ = writeln!(out, "        {drop_fn}({call_res});");
                        }
                        let file_lit = c_string_literal(&call_span.file);
                        let offset = call_span.start as u32;
                        let _ = writeln!(
                            out,
                            "        faro_trap(\"fail\", \"unhandled fallible call\", {file_lit}, {offset}u);"
                        );
                        let _ = writeln!(out, "    }}");
                        if has_proj {
                            store_projected_call_result(
                                ctx,
                                block_plan,
                                dst,
                                call_span,
                                out,
                                "    ",
                                |_, p_dst_expr, _, out, indent| {
                                    let _ =
                                        writeln!(out, "{indent}{p_dst_expr} = {call_res}.u.ok;");
                                    Ok(())
                                },
                            )?;
                        } else {
                            let _ = writeln!(out, "    {dst_expr} = {call_res}.u.ok;");
                        }
                    }
                } else if has_proj {
                    store_projected_call_result(
                        ctx,
                        block_plan,
                        dst,
                        call_span,
                        out,
                        "    ",
                        |_, p_dst_expr, _, out, indent| {
                            let _ = writeln!(out, "{indent}{p_dst_expr} = {call_res};");
                            Ok(())
                        },
                    )?;
                } else {
                    let _ = writeln!(out, "    {dst_expr} = {call_res};");
                }
            } else if has_proj {
                store_projected_call_result(
                    ctx,
                    block_plan,
                    dst,
                    call_span,
                    out,
                    "    ",
                    |_, p_dst_expr, _, out, indent| {
                        let _ = writeln!(out, "{indent}{p_dst_expr} = {call_dst_expr};");
                        Ok(())
                    },
                )?;
            }

            // 4. Drop any saved _old values after storing the call result (unprojected dst).
            if !has_proj {
                emit_drop_saved_olds(ctx, &saved_olds, out, "    ");
            }

            // 5. Edge drops & jump to next_bb.
            ctx.emit_edge_drops(block_plan, *next_bb, &next_err_side, out, "    ")?;
            ctx.emit_decreases_resets_for_edge(ctx.cur_bb, *next_bb, out, "    ");
            let _ = writeln!(out, "    goto bb{};", next_bb.0);
        }
        Terminator::Trap {
            kind,
            message,
            span: trap_span,
        } => {
            emit_simple_before_term(ctx, out)?;
            let k_lit = c_string_literal(kind);
            let m_lit = c_string_literal(message);
            let f_lit = c_string_literal(&trap_span.file);
            let offset = trap_span.start as u32;
            let _ = writeln!(out, "    faro_trap({k_lit}, {m_lit}, {f_lit}, {offset}u);");
        }
        Terminator::Unreachable => {
            emit_simple_before_term(ctx, out)?;
            let f_lit = c_string_literal(&span.file);
            let offset = span.start as u32;
            let _ = writeln!(
                out,
                "    faro_trap(\"unreachable\", \"entered unreachable code\", {f_lit}, {offset}u);"
            );
        }
    }
    Ok(())
}

pub(crate) struct PreparedCall {
    pub(crate) call_expr: String,
    pub(crate) ret_ty: Ty,
    pub(crate) is_fallible: bool,
    pub(crate) err_ty: Ty,
}

fn emit_rc_slice_buf_drops(
    ctx: &FnEmitCtx<'_, '_>,
    out: &mut String,
    indent: &str,
) -> Result<(), String> {
    for (buf_name, elem_ty, len, needs_drop) in &ctx.slice_bufs {
        if !*needs_drop {
            continue;
        }
        if let Some(drop_fn) = ctx.types.drop_fn_name(elem_ty) {
            let _ = writeln!(out, "{indent}if ({buf_name}_init) {{");
            let _ = writeln!(
                out,
                "{indent}    for (size_t _sbi = 0u; _sbi < {len}u; _sbi += 1u) {{\n\
                 {indent}        {drop_fn}({buf_name}[_sbi]);\n\
                 {indent}    }}"
            );
            let _ = writeln!(out, "{indent}    {buf_name}_init = false;");
            let _ = writeln!(out, "{indent}}}");
        }
    }
    Ok(())
}

fn emit_test_main(
    program: &MirProgram,
    cap_analysis: &CapAnalysis,
    type_info: &ProgramTypeInfo,
    types: &CTypeRegistry,
    fn_names: &BTreeMap<MirFnId, String>,
    opts: &CodegenOptions,
    out: &mut String,
) -> Result<(), String> {
    let emit_cap_ctx = !cap_analysis.caps.is_empty();
    out.push_str("int main(int argc, char **argv) {\n");
    out.push_str("    faro_rt_reset_stats();\n");
    out.push_str("    faro_rt_set_args(argc, argv);\n");
    out.push_str("    faro_init_globals();\n");
    if emit_cap_ctx {
        out.push_str("    FaroCapCtx faro_caps = {0};\n");
        out.push_str("    (void)faro_caps;\n");
    }
    for &test_id in &program.tests {
        let test_fn = program
            .get_fn(test_id)
            .ok_or_else(|| format!("missing test fn {test_id}"))?;
        if !test_matches_filter(test_fn, opts.test_filter.as_deref()) {
            continue;
        }
        let c_fn = fn_names
            .get(&test_id)
            .ok_or_else(|| format!("missing mangled name for {test_id}"))?;
        let ret_ty = type_info.fn_c_ret_ty(test_fn);
        let drop_opt = types.drop_fn_name(&ret_ty);
        let cap_arg = if emit_cap_ctx && cap_analysis.cap_using_fns.contains(&test_id) {
            "&faro_caps"
        } else {
            ""
        };
        let t_name = c_string_literal(&test_fn.name);
        if test_fn.is_fallible {
            let ret_c = c_ty_str(types, &ret_ty)?;
            out.push_str("    {\n");
            let _ = writeln!(out, "        {ret_c} faro_t_res = {c_fn}({cap_arg});");
            out.push_str("        bool faro_t_ok = faro_t_res.is_ok;\n");
            if let Some(drop_fn) = drop_opt {
                let _ = writeln!(out, "        {drop_fn}(faro_t_res);");
            }
            out.push_str("        if (!faro_t_ok) {\n");
            let _ = writeln!(
                out,
                "            fprintf(stderr, \"FARO_TEST_FAIL %s\\n\", {t_name});"
            );
            out.push_str("            faro_drop_globals();\n");
            out.push_str("            return 103;\n");
            out.push_str("        }\n");
            out.push_str("    }\n");
        } else if let Some(drop_fn) = drop_opt {
            let ret_c = c_ty_str(types, &ret_ty)?;
            let _ = writeln!(
                out,
                "    {{ {ret_c} faro_t_res = {c_fn}({cap_arg}); {drop_fn}(faro_t_res); }}"
            );
        } else {
            let _ = writeln!(out, "    (void){c_fn}({cap_arg});");
        }
        let _ = writeln!(out, "    printf(\"FARO_TEST_PASS %s\\n\", {t_name});");
        out.push_str("    fflush(stdout);\n");
    }
    out.push_str("    faro_drop_globals();\n");
    if opts.check_leaks {
        out.push_str(
            "    int64_t faro_leaks = faro_rt_live_allocs();\n\
             \x20   if (faro_leaks != 0) {\n\
             \x20       fprintf(stderr, \"faro leak check failed: %\" PRId64 \" live allocs\\n\", faro_leaks);\n\
             \x20       return 102;\n\
             \x20   }\n",
        );
    }
    out.push_str("    return 0;\n");
    out.push_str("}\n");
    Ok(())
}

fn emit_entry_main(
    program: &MirProgram,
    cap_analysis: &CapAnalysis,
    type_info: &ProgramTypeInfo,
    types: &CTypeRegistry,
    fn_names: &BTreeMap<MirFnId, String>,
    check_leaks: bool,
    out: &mut String,
) -> Result<(), String> {
    let emit_cap_ctx = !cap_analysis.caps.is_empty();
    out.push_str("int main(int argc, char **argv) {\n");
    out.push_str("    faro_rt_reset_stats();\n");
    out.push_str("    faro_rt_set_args(argc, argv);\n");
    out.push_str("    faro_init_globals();\n");
    if emit_cap_ctx {
        out.push_str("    FaroCapCtx faro_caps = {0};\n");
        out.push_str("    (void)faro_caps;\n");
    }
    if let Some(main_id) = program.entry_main {
        let main_fn = program
            .get_fn(main_id)
            .ok_or_else(|| format!("missing entry_main {main_id}"))?;
        let c_fn = fn_names
            .get(&main_id)
            .ok_or_else(|| format!("missing mangled name for {main_id}"))?;
        let ret_ty = type_info.fn_c_ret_ty(main_fn);
        let drop_opt = types.drop_fn_name(&ret_ty);
        let cap_arg = if emit_cap_ctx && cap_analysis.cap_using_fns.contains(&main_id) {
            "&faro_caps"
        } else {
            ""
        };
        if main_fn.is_fallible {
            let ret_c = c_ty_str(types, &ret_ty)?;
            let _ = writeln!(out, "    {ret_c} faro_m_res = {c_fn}({cap_arg});");
            out.push_str("    bool faro_m_ok = faro_m_res.is_ok;\n");
            if let Some(drop_fn) = drop_opt {
                let _ = writeln!(out, "    {drop_fn}(faro_m_res);");
            }
            out.push_str("    if (!faro_m_ok) {\n");
            out.push_str("        faro_drop_globals();\n");
            out.push_str("        fprintf(stderr, \"faro main failed\\n\");\n");
            out.push_str("        return 103;\n");
            out.push_str("    }\n");
        } else if let Some(drop_fn) = drop_opt {
            let ret_c = c_ty_str(types, &ret_ty)?;
            let _ = writeln!(out, "    {ret_c} faro_m_res = {c_fn}({cap_arg});");
            let _ = writeln!(out, "    {drop_fn}(faro_m_res);");
        } else {
            let _ = writeln!(out, "    (void){c_fn}({cap_arg});");
        }
    }
    out.push_str("    faro_drop_globals();\n");
    if check_leaks {
        out.push_str(
            "    int64_t faro_leaks = faro_rt_live_allocs();\n\
             \x20   if (faro_leaks != 0) {\n\
             \x20       fprintf(stderr, \"faro leak check failed: %\" PRId64 \" live allocs\\n\", faro_leaks);\n\
             \x20       return 102;\n\
             \x20   }\n",
        );
    }
    out.push_str("    return 0;\n");
    out.push_str("}\n");
    Ok(())
}

fn format_int_const(v: i128, ty: &Ty) -> Result<String, String> {
    let ty = normalize_ty(ty);
    let Ty::Prim(p) = ty else {
        return Err(format!(
            "integer constant {v} has non-primitive type `{}`",
            ty.display()
        ));
    };
    match p {
        PrimTy::I8 => {
            let val = i8::try_from(v).map_err(|_| format!("i8 constant out of range: {v}"))?;
            if val == i8::MIN {
                Ok("INT8_MIN".to_string())
            } else {
                Ok(format!("((int8_t){val})"))
            }
        }
        PrimTy::I16 => {
            let val = i16::try_from(v).map_err(|_| format!("i16 constant out of range: {v}"))?;
            if val == i16::MIN {
                Ok("INT16_MIN".to_string())
            } else {
                Ok(format!("((int16_t){val})"))
            }
        }
        PrimTy::I32 => {
            let val = i32::try_from(v).map_err(|_| format!("i32 constant out of range: {v}"))?;
            if val == i32::MIN {
                Ok("INT32_MIN".to_string())
            } else {
                Ok(format!("INT32_C({val})"))
            }
        }
        PrimTy::I64 => {
            let val = i64::try_from(v).map_err(|_| format!("i64 constant out of range: {v}"))?;
            if val == i64::MIN {
                Ok("INT64_MIN".to_string())
            } else {
                Ok(format!("INT64_C({val})"))
            }
        }
        PrimTy::Isize => {
            let val = i64::try_from(v).map_err(|_| format!("isize constant out of range: {v}"))?;
            if val == i64::MIN {
                Ok("((intptr_t)INT64_MIN)".to_string())
            } else {
                Ok(format!("((intptr_t)INT64_C({val}))"))
            }
        }
        PrimTy::U8 => {
            let val = u8::try_from(v).map_err(|_| format!("u8 constant out of range: {v}"))?;
            Ok(format!("((uint8_t){val}u)"))
        }
        PrimTy::U16 => {
            let val = u16::try_from(v).map_err(|_| format!("u16 constant out of range: {v}"))?;
            Ok(format!("((uint16_t){val}u)"))
        }
        PrimTy::U32 => {
            let val = u32::try_from(v).map_err(|_| format!("u32 constant out of range: {v}"))?;
            Ok(format!("UINT32_C({val})"))
        }
        PrimTy::U64 => {
            let val = u64::try_from(v).map_err(|_| format!("u64 constant out of range: {v}"))?;
            Ok(format!("UINT64_C({val})"))
        }
        PrimTy::Usize => {
            let val = u64::try_from(v).map_err(|_| format!("usize constant out of range: {v}"))?;
            Ok(format!("((size_t)UINT64_C({val}))"))
        }
        _ => Err(format!(
            "integer constant {v} has unsupported type `{}`",
            ty.display()
        )),
    }
}

fn format_float_const(v: f64, ty: &Ty) -> Result<String, String> {
    let ty = normalize_ty(ty);
    let is_f32 = matches!(ty, Ty::Prim(PrimTy::F32));
    let lit = if v.is_nan() {
        "((double)NAN)".to_string()
    } else if v.is_infinite() {
        if v.is_sign_negative() {
            "(-(double)INFINITY)".to_string()
        } else {
            "((double)INFINITY)".to_string()
        }
    } else {
        format!("{v:?}")
    };
    if is_f32 {
        Ok(format!("((float)({lit}))"))
    } else {
        Ok(format!("({lit})"))
    }
}

pub(crate) fn c_string_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for byte in s.bytes() {
        match byte {
            b'\\' => out.push_str("\\\\"),
            b'"' => out.push_str("\\\""),
            b'?' => out.push_str("\\?"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            0x20..=0x7e => out.push(byte as char),
            other => {
                let _ = write!(out, "\\{other:03o}");
            }
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_int_min_and_string_escapes_safely() {
        assert_eq!(
            format_int_const(i64::MIN as i128, &Ty::Prim(PrimTy::I64)).unwrap(),
            "INT64_MIN"
        );
        assert_eq!(
            format_int_const(i32::MIN as i128, &Ty::Prim(PrimTy::I32)).unwrap(),
            "INT32_MIN"
        );
        assert_eq!(c_string_literal("a\0b\"c\n"), "\"a\\000b\\\"c\\n\"");
        assert_eq!(c_string_literal("a??/b"), "\"a\\?\\?/b\"");
    }
}

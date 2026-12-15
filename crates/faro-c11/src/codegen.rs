//! Core MIR -> ISO C11 code generator with Perceus RC emission.

use crate::mangle::{mangle_field_name, mangle_fn_name, mangle_ident};
use crate::rc::{analyze_program_rc, BlockRcPlan, FnRcPlan, RcOp};
use crate::types::CTypeRegistry;
use faro_diag::Span;
use faro_mir::{
    BlockId, LocalId, MatchTestKind, MirCallee, MirConst, MirFn, MirFnId, MirParam, MirProgram,
    MirStmt, Operand, Place, Projection, Rvalue, Terminator,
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
}

impl Default for CodegenOptions {
    fn default() -> Self {
        Self {
            emit_main: true,
            emit_tests: false,
            check_leaks: true,
        }
    }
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
    let mut types = CTypeRegistry::from_program(program)?;
    ensure_program_types_registered(program, &mut types);

    let rc_plans = analyze_program_rc(program, &types);

    let mut fn_names = BTreeMap::new();
    for func in &program.fns {
        fn_names.insert(func.id, mangle_fn_name(program, func.id));
    }

    let mut helpers = HelperEmitter::new(&types);
    let mut fn_bodies = String::new();

    for func in &program.fns {
        if func.is_closure {
            return Err(format!(
                "closures are not yet supported in Task 1 C11 codegen (function `{}`)",
                func.name
            ));
        }
        if func.is_fallible {
            return Err(format!(
                "fallible functions are not yet supported in Task 1 C11 codegen (function `{}`)",
                func.name
            ));
        }
        let rc_plan = rc_plans.get(&func.id);
        emit_fn_def(
            program,
            func,
            &types,
            rc_plan,
            &fn_names,
            &mut helpers,
            &mut fn_bodies,
        )?;
    }

    let mut out = String::with_capacity(4096 + fn_bodies.len());
    out.push_str("#include \"faro_rt.h\"\n");
    out.push_str("#include <inttypes.h>\n");
    out.push_str("#include <math.h>\n");
    out.push_str("#include <stdio.h>\n");
    out.push_str("#include <string.h>\n\n");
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

    if !helpers.decls.is_empty() {
        out.push_str("/* Generated C11 runtime/equality/shift helpers */\n\n");
        out.push_str(&helpers.decls);
    }

    emit_globals_decls(program, &types, &fn_names, &mut out)?;
    emit_fn_forward_decls(program, &types, &fn_names, &mut out)?;
    out.push_str(&fn_bodies);

    if opts.emit_tests {
        emit_test_main(program, &types, &fn_names, opts.check_leaks, &mut out)?;
    } else if opts.emit_main {
        emit_entry_main(program, &types, &fn_names, opts.check_leaks, &mut out)?;
    }

    Ok(CodegenOutput {
        c_source: out,
        fn_names,
    })
}

fn ensure_program_types_registered(program: &MirProgram, types: &mut CTypeRegistry) {
    let _ = types.c_type(&Ty::Prim(PrimTy::Unit));
    let _ = types.c_type(&Ty::Prim(PrimTy::Bool));
    let _ = types.c_type(&Ty::Prim(PrimTy::Usize));
    for &fn_id in program.consts.values() {
        if let Some(f) = program.get_fn(fn_id) {
            let _ = types.c_type(&f.ret_ty);
        }
    }
}

fn c_ty_str(types: &CTypeRegistry, ty: &Ty) -> Result<String, String> {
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
        Ty::Named { name, .. } if matches!(name.as_str(), "Ref" | "MutRef" | "Ptr" | "MutPtr") => {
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

fn emit_globals_decls(
    program: &MirProgram,
    types: &CTypeRegistry,
    fn_names: &BTreeMap<MirFnId, String>,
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
        let inited = const_inited_c_name(name);
        let _ = writeln!(out, "FARO_MAYBE_UNUSED static {c_ty} {gname};");
        let _ = writeln!(out, "FARO_MAYBE_UNUSED static bool {inited} = false;");
    }

    for st in &program.statics {
        let c_ty = c_ty_str(types, &st.ty)?;
        let gname = static_global_c_name(&st.name);
        let _ = writeln!(out, "FARO_MAYBE_UNUSED static {c_ty} {gname};");
    }

    if !program.consts.is_empty() || !program.statics.is_empty() {
        out.push('\n');
    }

    let _ = fn_names;
    Ok(())
}

fn emit_fn_forward_decls(
    program: &MirProgram,
    types: &CTypeRegistry,
    fn_names: &BTreeMap<MirFnId, String>,
    out: &mut String,
) -> Result<(), String> {
    out.push_str("/* Function forward declarations */\n");
    for func in &program.fns {
        let sig = format_fn_signature(func, types, fn_names)?;
        let _ = writeln!(out, "FARO_MAYBE_UNUSED static {sig};");
    }
    out.push('\n');

    // Lazy init-once const getters (so inter-const dependencies initialize in demand order)
    for (name, &init_fn_id) in &program.consts {
        let init_fn = program
            .get_fn(init_fn_id)
            .ok_or_else(|| format!("missing const init function {init_fn_id} for `{name}`"))?;
        let c_ty = c_ty_str(types, &init_fn.ret_ty)?;
        let c_fn = fn_names
            .get(&init_fn_id)
            .ok_or_else(|| format!("missing mangled name for {init_fn_id}"))?;
        let gname = const_global_c_name(name);
        let inited = const_inited_c_name(name);
        let getter = const_getter_c_name(name);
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

    // faro_init_globals
    out.push_str("FARO_MAYBE_UNUSED static void faro_init_globals(void) {\n");
    for name in program.consts.keys() {
        let getter = const_getter_c_name(name);
        let _ = writeln!(out, "    (void){getter}();");
    }
    for st in &program.statics {
        let c_fn = fn_names
            .get(&st.init_fn)
            .ok_or_else(|| format!("missing mangled name for {}", st.init_fn))?;
        let gname = static_global_c_name(&st.name);
        let _ = writeln!(out, "    {gname} = {c_fn}();");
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

    Ok(())
}

fn format_fn_signature(
    func: &MirFn,
    types: &CTypeRegistry,
    fn_names: &BTreeMap<MirFnId, String>,
) -> Result<String, String> {
    let c_name = fn_names
        .get(&func.id)
        .ok_or_else(|| format!("missing function name for {}", func.id))?;
    let ret_c = c_ty_str(types, &func.ret_ty)?;
    if func.params.is_empty() {
        return Ok(format!("{ret_c} {c_name}(void)"));
    }
    let mut params = Vec::with_capacity(func.params.len());
    for p in &func.params {
        let p_c = c_ty_str(types, &p.ty)?;
        let pname = format!("p_{}", p.local.0);
        if p.mode == ParamMode::Inout {
            params.push(format!("{p_c} *{pname}"));
        } else {
            params.push(format!("{p_c} {pname}"));
        }
    }
    Ok(format!("{ret_c} {c_name}({})", params.join(", ")))
}

struct HelperEmitter<'a> {
    types: &'a CTypeRegistry,
    decls: String,
    emitted_str_cmp: bool,
    emitted_shifts: BTreeSet<(bool, String, String)>,
    emitted_eqs: BTreeSet<String>,
}

impl<'a> HelperEmitter<'a> {
    fn new(types: &'a CTypeRegistry) -> Self {
        Self {
            types,
            decls: String::new(),
            emitted_str_cmp: false,
            emitted_shifts: BTreeSet::new(),
            emitted_eqs: BTreeSet::new(),
        }
    }

    fn ensure_str_cmp(&mut self) -> &'static str {
        if !self.emitted_str_cmp {
            self.emitted_str_cmp = true;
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

    fn emit_eq_expr(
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
                "Option" | "Result" => {
                    let fn_name = self.ensure_composite_eq(program, &ty)?;
                    Ok(format!("{fn_name}({lhs}, {rhs})"))
                }
                "Vec" | "Bytes" | "Map" | "Store" | "Slice" | "MutSlice" | "StaticSlice"
                | "Shared" | "View" | "Atomic" | "Volatile" | "Mmio" | "Signal" | "TaskScope" => {
                    Err(format!(
                        "equality on `{}` is not yet supported in Task 1 C11 codegen",
                        ty.display()
                    ))
                }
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
                    } else if matches!(name.as_str(), "AllocErr" | "Ordering") {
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
        let fn_name = format!("faro_eq_{c_ty}");
        if !self.emitted_eqs.insert(fn_name.clone()) {
            return Ok(fn_name);
        }

        let mut body = String::new();
        match ty {
            Ty::Named { name, args } if name == "Handle" => {
                let _ = args;
                body.push_str("    return a.index == b.index && a.gen == b.gen;\n");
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
}

fn normalize_ty(ty: &Ty) -> Ty {
    match ty {
        Ty::IntVar => Ty::Prim(PrimTy::I64),
        Ty::FloatVar => Ty::Prim(PrimTy::F64),
        Ty::StrLit => Ty::Prim(PrimTy::String),
        other => other.clone(),
    }
}

struct FnEmitCtx<'a, 'b> {
    program: &'a MirProgram,
    func: &'a MirFn,
    types: &'a CTypeRegistry,
    fn_names: &'a BTreeMap<MirFnId, String>,
    helpers: &'b mut HelperEmitter<'a>,
    param_map: BTreeMap<LocalId, &'a MirParam>,
    narrow_at_block_entry: BTreeMap<BlockId, BTreeMap<String, NarrowFact>>,
    tmp_seq: usize,
}

impl<'a, 'b> FnEmitCtx<'a, 'b> {
    fn next_tmp(&mut self, prefix: &str) -> String {
        let id = self.tmp_seq;
        self.tmp_seq += 1;
        format!("faro_{prefix}_{id}")
    }

    fn local_lvalue(&self, local: LocalId) -> String {
        match self.param_map.get(&local) {
            Some(p) if p.mode == ParamMode::Inout => format!("(*p_{})", local.0),
            Some(_) => format!("p_{}", local.0),
            None => format!("l_{}", local.0),
        }
    }

    fn local_ty(&self, local: LocalId) -> Result<&Ty, String> {
        self.func
            .locals
            .get(local.0)
            .map(|l| &l.ty)
            .ok_or_else(|| format!("invalid local {local} in `{}`", self.func.name))
    }

    fn resolve_place_ty(&self, place: &Place) -> Result<Ty, String> {
        let mut ty = self.local_ty(place.local)?.clone();
        for proj in &place.projections {
            ty = match proj {
                Projection::Field(fname) => match &ty {
                    Ty::Named { name, .. } => {
                        let sdef = self.program.structs.get(name).ok_or_else(|| {
                            format!("unknown struct `{name}` in field projection `{fname}`")
                        })?;
                        sdef.fields
                            .iter()
                            .find(|(f, _)| f == fname)
                            .map(|(_, fty)| fty.clone())
                            .ok_or_else(|| format!("missing field `{fname}` on struct `{name}`"))?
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
                        if matches!(name.as_str(), "Ref" | "MutRef" | "Ptr" | "MutPtr") =>
                    {
                        args.first()
                            .cloned()
                            .ok_or_else(|| format!("pointer/ref `{name}` missing inner type"))?
                    }
                    _ => {
                        return Err(format!("cannot deref type `{}` in Task 1", ty.display()));
                    }
                },
            };
        }
        Ok(ty)
    }

    fn resolve_operand_ty(&self, op: &Operand) -> Result<Ty, String> {
        match op {
            Operand::Copy(place) | Operand::Move(place) => self.resolve_place_ty(place),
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
                    Ty::Fn {
                        params,
                        ret: Box::new(faro_types::ty::RetTy::pure(f.ret_ty.clone())),
                        uses: Vec::new(),
                    }
                }
            }),
        }
    }

    fn emit_const(&self, c: &MirConst) -> Result<String, String> {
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
            MirConst::FnRef(_) => Err(
                "function reference constants are not yet supported in Task 1 C11 codegen"
                    .to_string(),
            ),
        }
    }

    /// Emits index bounds checks into `out` (binding each `Projection::Index` to a temp `size_t`
    /// variable) and returns the C expression for `place` alongside its resolved `Ty`.
    fn lower_place_expr(
        &mut self,
        place: &Place,
        span: &Span,
        out: &mut String,
        indent: &str,
    ) -> Result<(String, Ty), String> {
        let mut expr = self.local_lvalue(place.local);
        let mut ty = self.local_ty(place.local)?.clone();

        for proj in &place.projections {
            match proj {
                Projection::Field(fname) => {
                    let cf = mangle_field_name(fname);
                    expr = format!("({expr}.{cf})");
                    ty = match &ty {
                        Ty::Named { name, .. } => {
                            let sdef = self.program.structs.get(name).ok_or_else(|| {
                                format!("unknown struct `{name}` in field `{fname}`")
                            })?;
                            sdef.fields
                                .iter()
                                .find(|(f, _)| f == fname)
                                .map(|(_, fty)| fty.clone())
                                .ok_or_else(|| format!("missing field `{fname}` on `{name}`"))?
                        }
                        _ => {
                            return Err(format!(
                                "field `{fname}` on non-struct `{}`",
                                ty.display()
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
                    expr = format!("(*({expr}))");
                    ty = match &ty {
                        Ty::Named { name, args }
                            if matches!(name.as_str(), "Ref" | "MutRef" | "Ptr" | "MutPtr") =>
                        {
                            args.first()
                                .cloned()
                                .ok_or_else(|| format!("pointer `{name}` missing inner type"))?
                        }
                        _ => {
                            return Err(format!(
                                "cannot deref `{}` in Task 1 C11 codegen",
                                ty.display()
                            ));
                        }
                    };
                }
                Projection::Index(idx_op) => {
                    let idx_expr = self.lower_operand_expr(idx_op, span, out, indent)?;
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
                            expr = format!(
                                "(*(const {c_elem} *)faro_vec_get({expr}, {idx_var}, {file_lit}, {offset}u))"
                            );
                            ty = elem;
                        }
                        Ty::Named { name, .. } if name == "Bytes" => {
                            expr = format!(
                                "(*(const uint8_t *)faro_vec_get({expr}, {idx_var}, {file_lit}, {offset}u))"
                            );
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

    fn lower_operand_expr(
        &mut self,
        op: &Operand,
        span: &Span,
        out: &mut String,
        indent: &str,
    ) -> Result<String, String> {
        match op {
            Operand::Copy(place) | Operand::Move(place) => {
                let (expr, _) = self.lower_place_expr(place, span, out, indent)?;
                Ok(expr)
            }
            Operand::Const(c) => self.emit_const(c),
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
                let ty = self.local_ty(*local)?.clone();
                if let Some(dup_fn) = self.types.dup_fn_name(&ty) {
                    let lv = self.local_lvalue(*local);
                    let _ = writeln!(out, "{indent}(void){dup_fn}({lv});");
                }
            }
            RcOp::DupPlace(place) => {
                let (expr, ty) = self.lower_place_expr(place, span, out, indent)?;
                if let Some(dup_fn) = self.types.dup_fn_name(&ty) {
                    let _ = writeln!(out, "{indent}(void){dup_fn}({expr});");
                }
            }
            RcOp::Drop(local) => {
                let ty = self.local_ty(*local)?.clone();
                if let Some(drop_fn) = self.types.drop_fn_name(&ty) {
                    let lv = self.local_lvalue(*local);
                    let _ = writeln!(out, "{indent}{drop_fn}({lv});");
                }
            }
            RcOp::DropPlace(place) => {
                let (expr, ty) = self.lower_place_expr(place, span, out, indent)?;
                if let Some(drop_fn) = self.types.drop_fn_name(&ty) {
                    let _ = writeln!(out, "{indent}{drop_fn}({expr});");
                }
            }
            RcOp::ResetReuse { src, dst: _ } => {
                let ty = self.local_ty(*src)?.clone();
                if let Some(drop_fn) = self.types.drop_fn_name(&ty) {
                    let lv = self.local_lvalue(*src);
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
        out: &mut String,
        indent: &str,
    ) -> Result<(), String> {
        let Some(drops) = plan.and_then(|p| p.edge_drops.get(&succ)) else {
            return Ok(());
        };
        for &local in drops {
            let ty = self.local_ty(local)?;
            if let Some(drop_fn) = self.types.drop_fn_name(ty) {
                let lv = self.local_lvalue(local);
                let _ = writeln!(out, "{indent}{drop_fn}({lv});");
            }
        }
        Ok(())
    }
}

fn emit_fn_def<'a>(
    program: &'a MirProgram,
    func: &'a MirFn,
    types: &'a CTypeRegistry,
    rc_plan: Option<&FnRcPlan>,
    fn_names: &'a BTreeMap<MirFnId, String>,
    helpers: &mut HelperEmitter<'a>,
    out: &mut String,
) -> Result<(), String> {
    let sig = format_fn_signature(func, types, fn_names)?;
    let _ = writeln!(out, "FARO_MAYBE_UNUSED static {sig} {{");

    let mut param_map = BTreeMap::new();
    for p in &func.params {
        param_map.insert(p.local, p);
        let _ = writeln!(out, "    (void)p_{};", p.local.0);
    }

    for local in &func.locals {
        if param_map.contains_key(&local.id) {
            continue;
        }
        let c_ty = c_ty_str(types, &local.ty)?;
        let zero = zero_init_for_ty(program, types, &local.ty)?;
        let _ = writeln!(out, "    {c_ty} l_{} = {zero};", local.id.0);
        let _ = writeln!(out, "    (void)l_{};", local.id.0);
    }

    if !func.locals.is_empty() {
        out.push('\n');
    }

    let jump_targets = collect_jump_targets(func);
    let narrow_at_block_entry = compute_narrowing(func);

    let mut ctx = FnEmitCtx {
        program,
        func,
        types,
        fn_names,
        helpers,
        param_map,
        narrow_at_block_entry,
        tmp_seq: 0,
    };

    for bb in &func.blocks {
        if jump_targets.contains(&bb.id) {
            let _ = writeln!(out, "bb{}: {{", bb.id.0);
        } else {
            out.push_str("    {\n");
        }

        let block_plan = rc_plan.and_then(|p| p.blocks.get(&bb.id));
        let mut narrow_state = ctx
            .narrow_at_block_entry
            .get(&bb.id)
            .cloned()
            .unwrap_or_default();

        for (stmt_idx, stmt) in bb.stmts.iter().enumerate() {
            if let Some(before_ops) = block_plan.and_then(|p| p.before_stmt.get(&stmt_idx)) {
                for op in before_ops {
                    ctx.emit_rc_op(op, &func.span, out, "    ")?;
                }
            }

            let after_ops = block_plan.and_then(|p| p.after_stmt.get(&stmt_idx));
            emit_stmt(&mut ctx, bb.id, stmt, after_ops, &mut narrow_state, out)?;
        }

        emit_terminator(&mut ctx, bb.id, &bb.terminator, block_plan, out)?;
        out.push_str("    }\n");
    }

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

fn emit_stmt(
    ctx: &mut FnEmitCtx<'_, '_>,
    bb_id: BlockId,
    stmt: &MirStmt,
    after_ops: Option<&Vec<RcOp>>,
    narrow_state: &mut BTreeMap<String, NarrowFact>,
    out: &mut String,
) -> Result<(), String> {
    let span = &ctx.func.span.clone();
    match stmt {
        MirStmt::Assign(dst, rvalue) => {
            let (dst_expr, dst_ty) = ctx.lower_place_expr(dst, span, out, "    ")?;

            // Save any DropOld / DropOldPlace values before executing the assignment.
            let mut saved_olds: Vec<(String, Ty)> = Vec::new();
            if let Some(ops) = after_ops {
                for op in ops {
                    match op {
                        RcOp::DropOld(old_local) => {
                            let old_ty = ctx.local_ty(*old_local)?.clone();
                            if ctx.types.drop_fn_name(&old_ty).is_some() {
                                let c_ty = c_ty_str(ctx.types, &old_ty)?;
                                let old_var = ctx.next_tmp("old");
                                let lv = ctx.local_lvalue(*old_local);
                                let _ = writeln!(out, "    {c_ty} {old_var} = {lv};");
                                saved_olds.push((old_var, old_ty));
                            }
                        }
                        RcOp::DropOldPlace(old_place) => {
                            let old_expr = if old_place == dst {
                                dst_expr.clone()
                            } else {
                                ctx.lower_place_expr(old_place, span, out, "    ")?.0
                            };
                            let old_ty = ctx.resolve_place_ty(old_place)?;
                            if ctx.types.drop_fn_name(&old_ty).is_some() {
                                let c_ty = c_ty_str(ctx.types, &old_ty)?;
                                let old_var = ctx.next_tmp("old");
                                let _ = writeln!(out, "    {c_ty} {old_var} = {old_expr};");
                                saved_olds.push((old_var, old_ty));
                            }
                        }
                        _ => {}
                    }
                }
            }

            emit_rvalue_assign(ctx, bb_id, &dst_expr, &dst_ty, rvalue, narrow_state, out)?;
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
            let val_expr = ctx.lower_operand_expr(value, span, out, "    ")?;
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
        MirStmt::Nop
        | MirStmt::ContractCheck { .. }
        | MirStmt::InvariantCheck { .. }
        | MirStmt::PushCap { .. }
        | MirStmt::PopCap
        | MirStmt::DiscardUnique { .. } => {
            // Task 1: Nop; Task 2 implements DiscardUnique; SP3 P3 implements contracts & caps.
        }
    }
    let _ = bb_id;
    Ok(())
}

fn emit_rvalue_assign(
    ctx: &mut FnEmitCtx<'_, '_>,
    _bb_id: BlockId,
    dst_expr: &str,
    dst_ty: &Ty,
    rvalue: &Rvalue,
    narrow_state: &BTreeMap<String, NarrowFact>,
    out: &mut String,
) -> Result<(), String> {
    let span = &ctx.func.span.clone();
    if let Rvalue::ArrayRepeat { elem, count } = rvalue {
        let elem_expr = ctx.lower_operand_expr(elem, span, out, "    ")?;
        let _count_expr = ctx.lower_operand_expr(count, span, out, "    ")?;
        let Ty::Array(elem_ty, len) = dst_ty else {
            return Err(format!(
                "ArrayRepeat destination must be fixed array in Task 1, got `{}`",
                dst_ty.display()
            ));
        };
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
        Rvalue::Use(op) => ctx.lower_operand_expr(op, span, out, "    "),
        Rvalue::Unary(op, inner) => {
            let inner_ty = normalize_ty(&ctx.resolve_operand_ty(inner)?);
            let val = ctx.lower_operand_expr(inner, span, out, "    ")?;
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
            let lhs_ty = normalize_ty(&ctx.resolve_operand_ty(lhs)?);
            let rhs_ty = normalize_ty(&ctx.resolve_operand_ty(rhs)?);
            let lhs_expr = ctx.lower_operand_expr(lhs, span, out, "    ")?;
            let rhs_expr = ctx.lower_operand_expr(rhs, span, out, "    ")?;
            lower_binary_expr(
                ctx, *op, dst_ty, &lhs_ty, &rhs_ty, &lhs_expr, &rhs_expr, &file_lit, offset,
            )
        }
        Rvalue::Tuple(ops) => {
            if ops.is_empty() {
                return Ok("((FaroUnit){0})".to_string());
            }
            let c_ty = c_ty_str(ctx.types, dst_ty)?;
            let mut fields = Vec::with_capacity(ops.len());
            for (i, op) in ops.iter().enumerate() {
                let expr = ctx.lower_operand_expr(op, span, out, "    ")?;
                fields.push(format!(".f{i} = {expr}"));
            }
            Ok(format!("(({c_ty}){{ {} }})", fields.join(", ")))
        }
        Rvalue::Array(ops) => {
            let c_ty = c_ty_str(ctx.types, dst_ty)?;
            match dst_ty {
                Ty::Array(_, len) => {
                    if *len == 0 || ops.is_empty() {
                        Ok(format!("(({c_ty}){{ 0 }})"))
                    } else {
                        let mut elems = Vec::with_capacity(ops.len());
                        for op in ops {
                            elems.push(ctx.lower_operand_expr(op, span, out, "    ")?);
                        }
                        Ok(format!(
                            "(({c_ty}){{ .data = {{ {} }} }})",
                            elems.join(", ")
                        ))
                    }
                }
                _ => Err(format!(
                    "Rvalue::Array destination `{}` not supported in Task 1",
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
                let mut inits = Vec::with_capacity(fields.len());
                for (fname, op) in fields {
                    let cf = mangle_field_name(fname);
                    let expr = ctx.lower_operand_expr(op, span, out, "    ")?;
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
                    let mut inits = Vec::with_capacity(fields.len());
                    for (i, op) in fields.iter().enumerate() {
                        let expr = ctx.lower_operand_expr(op, span, out, "    ")?;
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
                    let expr = ctx.lower_operand_expr(op, span, out, "    ")?;
                    Ok(format!("(({c_ty}){{ .is_some = true, .value = {expr} }})"))
                }
                None => Ok(format!("(({c_ty}){{ .is_some = false }})")),
            }
        }
        Rvalue::WrapResult { is_ok, value } => {
            let c_ty = c_ty_str(ctx.types, dst_ty)?;
            let expr = ctx.lower_operand_expr(value, span, out, "    ")?;
            if *is_ok {
                Ok(format!(
                    "(({c_ty}){{ .is_ok = true, .u = {{ .ok = {expr} }} }})"
                ))
            } else {
                Ok(format!(
                    "(({c_ty}){{ .is_ok = false, .u = {{ .err = {expr} }} }})"
                ))
            }
        }
        Rvalue::PlaceRef { place, is_mut: _ } => {
            let (p_expr, _) = ctx.lower_place_expr(place, span, out, "    ")?;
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
            let op_ty = normalize_ty(&ctx.resolve_operand_ty(op)?);
            let val = ctx.lower_operand_expr(op, span, out, "    ")?;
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
            let op_ty = normalize_ty(&ctx.resolve_operand_ty(op)?);
            let val = ctx.lower_operand_expr(op, span, out, "    ")?;
            match &op_ty {
                Ty::Named { name, .. } if name == "Option" => {
                    Ok(format!("((size_t)({val}.is_some ? 1u : 0u))"))
                }
                Ty::Named { name, .. } if name == "Result" => {
                    Ok(format!("((size_t)({val}.is_ok ? 0u : 1u))"))
                }
                Ty::Named { name, .. } if ctx.program.enums.contains_key(name) => {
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
            let base_ty = normalize_ty(&ctx.resolve_operand_ty(base)?);
            let base_expr = ctx.lower_operand_expr(base, span, out, "    ")?;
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
                Ty::Named { name, .. } if ctx.program.enums.contains_key(name) => {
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
            let scrut_ty = normalize_ty(&ctx.resolve_operand_ty(scrutinee)?);
            let scrut_expr = ctx.lower_operand_expr(scrutinee, span, out, "    ")?;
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
                    if has_payload {
                        Ok(format!("(({scrut_expr}).tag == {c_ty}_TAG_{v_ident})"))
                    } else {
                        Ok(format!("(({scrut_expr}) == {c_ty}_V_{v_ident})"))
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
        Rvalue::Closure { .. } => {
            Err("closures are not yet supported in Task 1 C11 codegen".to_string())
        }
        Rvalue::ReadOld(_) => Err(
            "contract `old(...)` captures are not yet supported in Task 1 C11 codegen".to_string(),
        ),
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

fn emit_terminator(
    ctx: &mut FnEmitCtx<'_, '_>,
    _bb_id: BlockId,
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
            ctx.emit_edge_drops(block_plan, *target, out, "    ")?;
            let _ = writeln!(out, "    goto bb{};", target.0);
        }
        Terminator::Branch {
            cond,
            then_bb,
            else_bb,
        } => {
            emit_simple_before_term(ctx, out)?;
            let cond_expr = ctx.lower_operand_expr(cond, span, out, "    ")?;
            let _ = writeln!(out, "    if ({cond_expr}) {{");
            ctx.emit_edge_drops(block_plan, *then_bb, out, "        ")?;
            let _ = writeln!(out, "        goto bb{};", then_bb.0);
            let _ = writeln!(out, "    }} else {{");
            ctx.emit_edge_drops(block_plan, *else_bb, out, "        ")?;
            let _ = writeln!(out, "        goto bb{};", else_bb.0);
            let _ = writeln!(out, "    }}");
        }
        Terminator::Return(op) => {
            emit_simple_before_term(ctx, out)?;
            let ret_c = c_ty_str(ctx.types, &ctx.func.ret_ty)?;
            let ret_expr = ctx.lower_operand_expr(op, span, out, "    ")?;
            let ret_var = ctx.next_tmp("ret");
            let _ = writeln!(out, "    {ret_c} {ret_var} = {ret_expr};");
            if let Some(after_drops) = block_plan.map(|p| &p.after_term_drops) {
                for &local in after_drops {
                    let ty = ctx.local_ty(local)?;
                    if let Some(drop_fn) = ctx.types.drop_fn_name(ty) {
                        let lv = ctx.local_lvalue(local);
                        let _ = writeln!(out, "    {drop_fn}({lv});");
                    }
                }
            }
            let _ = writeln!(out, "    return {ret_var};");
        }
        Terminator::Fail(_) => {
            return Err(format!(
                "Terminator::Fail is not yet supported in Task 1 C11 codegen (fn `{}`)",
                ctx.func.name
            ));
        }
        Terminator::Call {
            callee,
            args,
            dst,
            next_bb,
            unwind_fail_bb,
            span: call_span,
        } => {
            if unwind_fail_bb.is_some() {
                return Err(format!(
                    "fallible unwind calls are not yet supported in Task 1 C11 codegen (fn `{}`)",
                    ctx.func.name
                ));
            }

            // 1. Run non-DropOld ops from before_term.
            if let Some(ops) = block_plan.map(|p| &p.before_term) {
                for op in ops {
                    match op {
                        RcOp::DropOld(_) | RcOp::DropOldPlace(_) => {}
                        _ => ctx.emit_rc_op(op, call_span, out, "    ")?,
                    }
                }
            }

            // 2. Evaluate dst place and save DropOld / DropOldPlace before executing the call.
            let (dst_expr, dst_ty) = ctx.lower_place_expr(dst, call_span, out, "    ")?;
            let mut saved_olds: Vec<(String, Ty)> = Vec::new();
            if let Some(ops) = block_plan.map(|p| &p.before_term) {
                for op in ops {
                    match op {
                        RcOp::DropOld(old_local) => {
                            let old_ty = ctx.local_ty(*old_local)?.clone();
                            if ctx.types.drop_fn_name(&old_ty).is_some() {
                                let c_ty = c_ty_str(ctx.types, &old_ty)?;
                                let old_var = ctx.next_tmp("old");
                                let lv = ctx.local_lvalue(*old_local);
                                let _ = writeln!(out, "    {c_ty} {old_var} = {lv};");
                                saved_olds.push((old_var, old_ty));
                            }
                        }
                        RcOp::DropOldPlace(old_place) => {
                            let old_expr = if old_place == dst {
                                dst_expr.clone()
                            } else {
                                ctx.lower_place_expr(old_place, call_span, out, "    ")?.0
                            };
                            let old_ty = ctx.resolve_place_ty(old_place)?;
                            if ctx.types.drop_fn_name(&old_ty).is_some() {
                                let c_ty = c_ty_str(ctx.types, &old_ty)?;
                                let old_var = ctx.next_tmp("old");
                                let _ = writeln!(out, "    {c_ty} {old_var} = {old_expr};");
                                saved_olds.push((old_var, old_ty));
                            }
                        }
                        _ => {}
                    }
                }
            }

            // 3. Emit the call and store into dst.
            match callee {
                MirCallee::Fn(fn_id) => {
                    let callee_fn = ctx
                        .program
                        .get_fn(*fn_id)
                        .ok_or_else(|| format!("missing callee {fn_id}"))?;
                    let c_fn = ctx
                        .fn_names
                        .get(fn_id)
                        .ok_or_else(|| format!("missing mangled name for {fn_id}"))?;
                    let mut c_args = Vec::with_capacity(args.len());
                    for (idx, arg) in args.iter().enumerate() {
                        let expected_inout = callee_fn
                            .params
                            .get(idx)
                            .is_some_and(|p| p.mode == ParamMode::Inout);
                        if let Some(inout_place) = &arg.inout_place {
                            let (p_expr, _) =
                                ctx.lower_place_expr(inout_place, call_span, out, "    ")?;
                            c_args.push(format!("(&({p_expr}))"));
                        } else if expected_inout {
                            let arg_expr =
                                ctx.lower_operand_expr(&arg.operand, call_span, out, "    ")?;
                            let arg_ty = ctx.resolve_operand_ty(&arg.operand)?;
                            let c_arg_ty = c_ty_str(ctx.types, &arg_ty)?;
                            let tmp_inout = ctx.next_tmp("inout");
                            let _ = writeln!(out, "    {c_arg_ty} {tmp_inout} = {arg_expr};");
                            c_args.push(format!("(&{tmp_inout})"));
                        } else {
                            let arg_expr =
                                ctx.lower_operand_expr(&arg.operand, call_span, out, "    ")?;
                            c_args.push(arg_expr);
                        }
                    }
                    let dst_c = c_ty_str(ctx.types, &dst_ty)?;
                    let call_res = ctx.next_tmp("call");
                    let _ = writeln!(
                        out,
                        "    {dst_c} {call_res} = {c_fn}({});",
                        c_args.join(", ")
                    );
                    let _ = writeln!(out, "    {dst_expr} = {call_res};");
                }
                MirCallee::Builtin { target, method }
                    if target.is_empty() && method == "assert" =>
                {
                    let cond_arg = args
                        .first()
                        .ok_or_else(|| "assert() missing condition argument".to_string())?;
                    let cond_expr =
                        ctx.lower_operand_expr(&cond_arg.operand, call_span, out, "    ")?;
                    let file_lit = c_string_literal(&call_span.file);
                    let offset = call_span.start as u32;
                    let _ = writeln!(
                        out,
                        "    if (!({cond_expr})) {{ faro_trap(\"assertion\", \"assertion failed\", {file_lit}, {offset}u); }}"
                    );
                    let _ = writeln!(out, "    {dst_expr} = ((FaroUnit){{0}});");
                }
                MirCallee::Builtin { target, method } => {
                    return Err(format!(
                        "builtin `{target}.{method}` is not yet supported in Task 1 C11 codegen (will be lowered in Task 3)"
                    ));
                }
                MirCallee::Indirect(_) => {
                    return Err(
                        "indirect closure calls are not yet supported in Task 1 C11 codegen"
                            .to_string(),
                    );
                }
                MirCallee::CapOp { cap_name, op_name } => {
                    return Err(format!(
                        "capability op `{cap_name}.{op_name}` is not yet supported in Task 1 C11 codegen"
                    ));
                }
            }

            // 4. Drop any saved _old values after storing the call result.
            for (old_var, old_ty) in saved_olds {
                if let Some(drop_fn) = ctx.types.drop_fn_name(&old_ty) {
                    let _ = writeln!(out, "    {drop_fn}({old_var});");
                }
            }

            // 5. Edge drops & jump to next_bb.
            ctx.emit_edge_drops(block_plan, *next_bb, out, "    ")?;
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

fn emit_test_main(
    program: &MirProgram,
    types: &CTypeRegistry,
    fn_names: &BTreeMap<MirFnId, String>,
    check_leaks: bool,
    out: &mut String,
) -> Result<(), String> {
    out.push_str("int main(void) {\n");
    out.push_str("    faro_rt_reset_stats();\n");
    out.push_str("    faro_init_globals();\n");
    for &test_id in &program.tests {
        let test_fn = program
            .get_fn(test_id)
            .ok_or_else(|| format!("missing test fn {test_id}"))?;
        let c_fn = fn_names
            .get(&test_id)
            .ok_or_else(|| format!("missing mangled name for {test_id}"))?;
        if let Some(drop_fn) = types.drop_fn_name(&test_fn.ret_ty) {
            let ret_c = c_ty_str(types, &test_fn.ret_ty)?;
            let _ = writeln!(
                out,
                "    {{ {ret_c} faro_t_res = {c_fn}(); {drop_fn}(faro_t_res); }}"
            );
        } else {
            let _ = writeln!(out, "    (void){c_fn}();");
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

fn emit_entry_main(
    program: &MirProgram,
    types: &CTypeRegistry,
    fn_names: &BTreeMap<MirFnId, String>,
    check_leaks: bool,
    out: &mut String,
) -> Result<(), String> {
    out.push_str("int main(void) {\n");
    out.push_str("    faro_rt_reset_stats();\n");
    out.push_str("    faro_init_globals();\n");
    if let Some(main_id) = program.entry_main {
        let main_fn = program
            .get_fn(main_id)
            .ok_or_else(|| format!("missing entry_main {main_id}"))?;
        let c_fn = fn_names
            .get(&main_id)
            .ok_or_else(|| format!("missing mangled name for {main_id}"))?;
        if let Some(drop_fn) = types.drop_fn_name(&main_fn.ret_ty) {
            let ret_c = c_ty_str(types, &main_fn.ret_ty)?;
            let _ = writeln!(out, "    {ret_c} faro_m_res = {c_fn}();");
            let _ = writeln!(out, "    {drop_fn}(faro_m_res);");
        } else {
            let _ = writeln!(out, "    (void){c_fn}();");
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

fn c_string_literal(s: &str) -> String {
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

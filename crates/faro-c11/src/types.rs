//! Deterministic C11 type layout emitter and Perceus RC classification.

use crate::mangle::{mangle_c_export_name, mangle_field_name, mangle_ident, mangle_type_name};
use faro_mir::{MirConst, MirProgram, MirStructDef, Rvalue};
use faro_types::ty::{PrimTy, Ty};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;

/// Perceus reference-counting classification for a Faro type lowered to C11.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RcKind {
    /// Trivial/borrowed value: bitwise copyable with zero RC operations.
    Copy,
    /// Direct runtime heap-managed RC type (`FaroStr`, `FaroVec`, `FaroMap`, `FaroStore`).
    RcHeap,
    /// Aggregate containing one or more `RcHeap` or `Composite` sub-values; needs generated `dup`/`drop`.
    Composite,
}

#[derive(Debug, Clone)]
enum TypeDeclKind {
    Struct {
        c_name: String,
        fields: Vec<(String, Ty)>,
        rc_kind: RcKind,
        is_packed: bool,
        align: Option<usize>,
    },
    UnitEnum {
        c_name: String,
        variants: Vec<String>,
    },
    TaggedEnum {
        c_name: String,
        variants: Vec<(String, Vec<Ty>)>,
        rc_kind: RcKind,
    },
    Tuple {
        c_name: String,
        elems: Vec<Ty>,
        rc_kind: RcKind,
    },
    Array {
        c_name: String,
        elem: Ty,
        len: usize,
        rc_kind: RcKind,
    },
    Option {
        c_name: String,
        inner: Ty,
        rc_kind: RcKind,
    },
    Result {
        c_name: String,
        ok: Ty,
        err: Ty,
        rc_kind: RcKind,
    },
    Range {
        c_name: String,
        inner: Ty,
        rc_kind: RcKind,
    },
    ErrorUnion {
        c_name: String,
        errs: Vec<String>,
        rc_kind: RcKind,
    },
    Shared {
        c_name: String,
        inner: Option<Ty>,
    },
    Atomic {
        c_name: String,
        inner: Ty,
    },
    Signal {
        c_name: String,
    },
    Closure {
        c_name: String,
    },
    View {
        c_name: String,
    },
}

impl TypeDeclKind {
    fn c_name(&self) -> &str {
        match self {
            TypeDeclKind::Struct { c_name, .. }
            | TypeDeclKind::UnitEnum { c_name, .. }
            | TypeDeclKind::TaggedEnum { c_name, .. }
            | TypeDeclKind::Tuple { c_name, .. }
            | TypeDeclKind::Array { c_name, .. }
            | TypeDeclKind::Option { c_name, .. }
            | TypeDeclKind::Result { c_name, .. }
            | TypeDeclKind::Range { c_name, .. }
            | TypeDeclKind::ErrorUnion { c_name, .. }
            | TypeDeclKind::Shared { c_name, .. }
            | TypeDeclKind::Atomic { c_name, .. }
            | TypeDeclKind::Signal { c_name }
            | TypeDeclKind::Closure { c_name }
            | TypeDeclKind::View { c_name } => c_name,
        }
    }

    fn rc_kind(&self) -> RcKind {
        match self {
            TypeDeclKind::Struct { rc_kind, .. }
            | TypeDeclKind::TaggedEnum { rc_kind, .. }
            | TypeDeclKind::Tuple { rc_kind, .. }
            | TypeDeclKind::Array { rc_kind, .. }
            | TypeDeclKind::Option { rc_kind, .. }
            | TypeDeclKind::Result { rc_kind, .. }
            | TypeDeclKind::Range { rc_kind, .. }
            | TypeDeclKind::ErrorUnion { rc_kind, .. } => *rc_kind,
            TypeDeclKind::Shared { .. }
            | TypeDeclKind::Closure { .. }
            | TypeDeclKind::View { .. } => RcKind::Composite,
            TypeDeclKind::UnitEnum { .. }
            | TypeDeclKind::Atomic { .. }
            | TypeDeclKind::Signal { .. } => RcKind::Copy,
        }
    }

    fn is_unit_enum(&self) -> bool {
        matches!(self, TypeDeclKind::UnitEnum { .. })
    }

    fn is_struct_backed(&self) -> bool {
        !matches!(
            self,
            TypeDeclKind::UnitEnum { .. } | TypeDeclKind::Atomic { .. }
        )
    }
}

type EnumDef = (Vec<String>, BTreeMap<String, Vec<Ty>>);

/// Registry mapping Faro MIR types to deterministic C11 types, layouts, and RC helpers.
#[derive(Debug, Clone)]
pub struct CTypeRegistry {
    freestanding: bool,
    repr_c_structs: BTreeSet<String>,
    user_structs: BTreeMap<String, MirStructDef>,
    user_enums: BTreeMap<String, EnumDef>,
    named_rc_kinds: HashMap<String, RcKind>,
    decls: BTreeMap<String, TypeDeclKind>,
}

impl Default for CTypeRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl CTypeRegistry {
    /// Creates an empty [`CTypeRegistry`] without a [`MirProgram`].
    pub fn new() -> Self {
        let mut named_rc_kinds = HashMap::new();
        named_rc_kinds.insert("AllocErr".to_string(), RcKind::Copy);
        named_rc_kinds.insert("IoErr".to_string(), RcKind::Copy);
        named_rc_kinds.insert("Ordering".to_string(), RcKind::Copy);
        named_rc_kinds.insert("PanicInfo".to_string(), RcKind::Copy);
        named_rc_kinds.insert("ProcessOutput".to_string(), RcKind::Composite);
        Self {
            freestanding: false,
            repr_c_structs: BTreeSet::new(),
            user_structs: BTreeMap::new(),
            user_enums: BTreeMap::new(),
            named_rc_kinds,
            decls: BTreeMap::new(),
        }
    }

    /// Scans `program` (structs, enums, statics, and all function signatures/locals/constants)
    /// and constructs a validated [`CTypeRegistry`].
    ///
    /// Returns `Err` if any structs/enums form an illegal by-value recursive layout cycle.
    pub fn from_program(program: &MirProgram) -> Result<Self, String> {
        Self::from_program_with_mode(program, false)
    }

    /// Scans `program` and constructs a validated [`CTypeRegistry`] configured for hosted or
    /// freestanding (`freestanding = true`, static-only `str`) RC classification.
    pub fn from_program_with_mode(
        program: &MirProgram,
        freestanding: bool,
    ) -> Result<Self, String> {
        let mut reg = Self::new();
        reg.freestanding = freestanding;

        for (name, sdef) in &program.structs {
            if sdef.is_repr_c {
                reg.repr_c_structs.insert(name.clone());
            }
            reg.user_structs.insert(name.clone(), sdef.clone());
        }

        for (name, variants) in &program.enums {
            if reg.user_structs.contains_key(name) {
                return Err(format!(
                    "C11 type name collision between struct and enum `{name}`"
                ));
            }
            let payloads = program.enum_payloads.get(name).cloned().unwrap_or_default();
            reg.user_enums
                .insert(name.clone(), (variants.clone(), payloads));
        }

        reg.compute_named_rc_kinds();

        // Register all user structs and enums + their fields/payloads.
        for name in program.structs.keys() {
            let ty = Ty::Named {
                name: name.clone(),
                args: Vec::new(),
            };
            reg.register_ty(&ty);
        }
        for name in program.enums.keys() {
            let ty = Ty::Named {
                name: name.clone(),
                args: Vec::new(),
            };
            reg.register_ty(&ty);
        }

        // Register statics.
        for st in &program.statics {
            reg.register_ty(&st.ty);
        }

        // Register all types reachable from functions.
        for func in &program.fns {
            reg.register_ty(&func.ret_ty);
            for p in &func.params {
                reg.register_ty(&p.ty);
            }
            for l in &func.locals {
                reg.register_ty(&l.ty);
            }
            for bb in &func.blocks {
                for stmt in &bb.stmts {
                    if let faro_mir::MirStmt::Assign(_, rv) = stmt {
                        reg.register_rvalue_tys(rv);
                    }
                }
            }
        }

        // Validate collision freedom and topological order eagerly.
        reg.validate_no_collisions()?;
        let _ = reg.topo_order()?;
        Ok(reg)
    }

    fn validate_no_collisions(&self) -> Result<(), String> {
        const RESERVED_RT_NAMES: &[&str] = &[
            "FaroUnit",
            "FaroStr",
            "FaroSlice",
            "FaroVec",
            "FaroStringBuilder",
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
        ];

        for name in &self.repr_c_structs {
            let export_name = mangle_c_export_name(name);
            if RESERVED_RT_NAMES.contains(&export_name.as_str())
                || export_name.starts_with("FaroT_")
            {
                return Err(format!(
                    "@repr(C) export name `{name}` (`{export_name}`) collides with reserved runtime/compiler type name"
                ));
            }
        }

        let mut seen_c_names: HashMap<String, String> = HashMap::new();
        for (key, decl) in &self.decls {
            let c_name = decl.c_name().to_string();
            if let Some(prev_key) = seen_c_names.insert(c_name.clone(), key.clone()) {
                return Err(format!(
                    "C11 type name collision on `{c_name}` between `{prev_key}` and `{key}`"
                ));
            }
            match decl {
                TypeDeclKind::Struct { c_name, fields, .. } => {
                    let mut seen_fields = HashSet::new();
                    for (fname, _) in fields {
                        let c_field = mangle_field_name(fname);
                        if !seen_fields.insert(c_field.clone()) {
                            return Err(format!(
                                "C11 field name collision in struct `{c_name}` on `{c_field}` (field `{fname}`)"
                            ));
                        }
                    }
                }
                TypeDeclKind::UnitEnum { c_name, variants } => {
                    let mut seen_vars = HashSet::new();
                    for var in variants {
                        let v_ident = mangle_ident(var);
                        if !seen_vars.insert(v_ident.clone()) {
                            return Err(format!(
                                "C11 enum variant collision in `{c_name}` on `{v_ident}` (variant `{var}`)"
                            ));
                        }
                    }
                }
                TypeDeclKind::TaggedEnum {
                    c_name, variants, ..
                } => {
                    let mut seen_tags = HashSet::new();
                    let mut seen_union_fields = HashSet::new();
                    let has_unit = variants.iter().any(|(_, tys)| tys.is_empty());
                    if has_unit || variants.is_empty() {
                        seen_union_fields.insert("faro_unit_empty".to_string());
                    }
                    for (var, tys) in variants {
                        let v_tag = mangle_ident(var);
                        if !seen_tags.insert(v_tag.clone()) {
                            return Err(format!(
                                "C11 enum tag collision in `{c_name}` on `{v_tag}` (variant `{var}`)"
                            ));
                        }
                        if !tys.is_empty() {
                            let v_field = mangle_field_name(var);
                            if !seen_union_fields.insert(v_field.clone()) {
                                return Err(format!(
                                    "C11 enum union member collision in `{c_name}` on `{v_field}` (variant `{var}`)"
                                ));
                            }
                        }
                    }
                }
                TypeDeclKind::ErrorUnion { c_name, errs, .. } => {
                    let mut seen_fields = HashSet::new();
                    for ename in errs {
                        let e_field = mangle_field_name(ename);
                        if !seen_fields.insert(e_field.clone()) {
                            return Err(format!(
                                "C11 error union member collision in `{c_name}` on `{e_field}` (error `{ename}`)"
                            ));
                        }
                    }
                }
                _ => {}
            }
        }

        Ok(())
    }

    fn compute_named_rc_kinds(&mut self) {
        for name in self.user_structs.keys() {
            self.named_rc_kinds.insert(name.clone(), RcKind::Copy);
        }
        for name in self.user_enums.keys() {
            self.named_rc_kinds.insert(name.clone(), RcKind::Copy);
        }

        loop {
            let mut changed = false;

            let struct_names: Vec<String> = self.user_structs.keys().cloned().collect();
            for name in struct_names {
                let sdef = &self.user_structs[&name];
                let needs_composite = sdef
                    .fields
                    .iter()
                    .any(|(_, fty)| self.rc_kind(fty) != RcKind::Copy);
                if needs_composite && self.named_rc_kinds.get(&name) != Some(&RcKind::Composite) {
                    self.named_rc_kinds.insert(name, RcKind::Composite);
                    changed = true;
                }
            }

            let enum_names: Vec<String> = self.user_enums.keys().cloned().collect();
            for name in enum_names {
                let (variants, payloads) = &self.user_enums[&name];
                let needs_composite = variants.iter().any(|v| {
                    payloads
                        .get(v)
                        .is_some_and(|tys| tys.iter().any(|pty| self.rc_kind(pty) != RcKind::Copy))
                });
                if needs_composite && self.named_rc_kinds.get(&name) != Some(&RcKind::Composite) {
                    self.named_rc_kinds.insert(name, RcKind::Composite);
                    changed = true;
                }
            }

            if !changed {
                break;
            }
        }
    }

    fn register_rvalue_tys(&mut self, rv: &Rvalue) {
        match rv {
            Rvalue::Use(op)
            | Rvalue::Unary(_, op)
            | Rvalue::Len(op)
            | Rvalue::Discriminant(op)
            | Rvalue::ExtractField { base: op, .. }
            | Rvalue::MatchTest { scrutinee: op, .. } => self.register_operand_tys(op),
            Rvalue::Binary(_, a, b) | Rvalue::ArrayRepeat { elem: a, count: b } => {
                self.register_operand_tys(a);
                self.register_operand_tys(b);
            }
            Rvalue::Tuple(ops) | Rvalue::Array(ops) => {
                for op in ops {
                    self.register_operand_tys(op);
                }
            }
            Rvalue::Struct { type_name, fields } => {
                self.register_ty(&Ty::Named {
                    name: type_name.clone(),
                    args: Vec::new(),
                });
                for (_, op) in fields {
                    self.register_operand_tys(op);
                }
            }
            Rvalue::Enum {
                enum_name, fields, ..
            } => {
                self.register_ty(&Ty::Named {
                    name: enum_name.clone(),
                    args: Vec::new(),
                });
                for op in fields {
                    self.register_operand_tys(op);
                }
            }
            Rvalue::WrapOption(Some(op)) | Rvalue::WrapResult { value: op, .. } => {
                self.register_operand_tys(op);
            }
            Rvalue::Closure { captures, .. } => {
                self.register_ty(&Ty::Fn {
                    params: Vec::new(),
                    ret: Box::new(faro_types::ty::RetTy::pure(Ty::Prim(PrimTy::Unit))),
                    uses: Vec::new(),
                });
                for (_, op) in captures {
                    self.register_operand_tys(op);
                }
            }
            Rvalue::WrapOption(None)
            | Rvalue::PlaceRef { .. }
            | Rvalue::ReadStatic(_)
            | Rvalue::ReadConst(_)
            | Rvalue::ReadOld(_) => {}
        }
    }

    fn register_operand_tys(&mut self, op: &faro_mir::Operand) {
        if let faro_mir::Operand::Const(MirConst::Int(_, ty) | MirConst::Float(_, ty)) = op {
            self.register_ty(ty);
        }
    }

    /// Returns the [`RcKind`] classification of `ty`.
    pub fn rc_kind(&self, ty: &Ty) -> RcKind {
        match ty {
            Ty::Prim(p) => match p {
                PrimTy::String | PrimTy::Str | PrimTy::StaticStr => {
                    if self.freestanding {
                        RcKind::Copy
                    } else {
                        RcKind::RcHeap
                    }
                }
                _ => RcKind::Copy,
            },
            Ty::StrLit => {
                if self.freestanding {
                    RcKind::Copy
                } else {
                    RcKind::RcHeap
                }
            }
            Ty::IntVar | Ty::FloatVar | Ty::Error | Ty::TypeParam(_) => RcKind::Copy,
            Ty::Range(inner) => {
                if self.rc_kind(inner) == RcKind::Copy {
                    RcKind::Copy
                } else {
                    RcKind::Composite
                }
            }
            Ty::Array(elem, _) => {
                if self.rc_kind(elem) == RcKind::Copy {
                    RcKind::Copy
                } else {
                    RcKind::Composite
                }
            }
            Ty::Tuple(elems) => {
                if elems.iter().all(|e| self.rc_kind(e) == RcKind::Copy) {
                    RcKind::Copy
                } else {
                    RcKind::Composite
                }
            }
            Ty::Fn { .. } => RcKind::Composite,
            Ty::ErrorUnion(errs) => {
                let all_copy = errs.iter().all(|e| {
                    self.rc_kind(&Ty::Named {
                        name: e.clone(),
                        args: Vec::new(),
                    }) == RcKind::Copy
                });
                if all_copy {
                    RcKind::Copy
                } else {
                    RcKind::Composite
                }
            }
            Ty::Named { name, args } => match name.as_str() {
                "String" | "str" => {
                    if self.freestanding {
                        RcKind::Copy
                    } else {
                        RcKind::RcHeap
                    }
                }
                "Bytes" | "Vec" | "Map" | "Store" | "StringBuilder" => RcKind::RcHeap,
                "Slice" | "MutSlice" | "StaticSlice" | "Handle" | "Ref" | "MutRef" | "Ptr"
                | "MutPtr" | "Atomic" | "Mmio" | "Volatile" | "PanicInfo" | "Signal"
                | "TaskScope" => RcKind::Copy,
                "Shared" | "View" => RcKind::Composite,
                "Option" => match args.first() {
                    Some(inner) if self.rc_kind(inner) != RcKind::Copy => RcKind::Composite,
                    _ => RcKind::Copy,
                },
                "Result" => {
                    if args.iter().any(|a| self.rc_kind(a) != RcKind::Copy) {
                        RcKind::Composite
                    } else {
                        RcKind::Copy
                    }
                }
                _ => self
                    .named_rc_kinds
                    .get(name)
                    .copied()
                    .unwrap_or(RcKind::Copy),
            },
        }
    }

    /// Returns the C11 type expression for `ty`, registering any newly encountered composite types.
    pub fn c_type(&mut self, ty: &Ty) -> String {
        self.register_ty(ty);
        self.c_type_name(ty)
    }

    /// Read-only lookup of the C11 type expression for `ty` (returns `None` if a custom/composite
    /// declaration has not yet been registered in `self`).
    pub fn c_type_of(&self, ty: &Ty) -> Option<String> {
        let key = self.canonical_key(ty);
        if self.is_builtin_scalar_or_rt_key(&key)
            || matches!(
                ty,
                Ty::Named { name, .. }
                    if matches!(
                        name.as_str(),
                        "Ref" | "MutRef" | "Ptr" | "MutPtr" | "Mmio" | "Volatile"
                    )
            )
            || self.decls.contains_key(&key)
        {
            Some(self.c_type_name(ty))
        } else {
            None
        }
    }

    /// Returns the C11 `dup` function name for `ty`, or `None` if `ty` is `RcKind::Copy`.
    pub fn dup_fn_name(&self, ty: &Ty) -> Option<String> {
        match self.rc_kind(ty) {
            RcKind::Copy => None,
            RcKind::RcHeap => Some(self.rc_heap_op_name(ty, true)),
            RcKind::Composite => Some(format!("faro_dup_{}", self.c_type_name(ty))),
        }
    }

    /// Returns the C11 `drop` function name for `ty`, or `None` if `ty` is `RcKind::Copy`.
    pub fn drop_fn_name(&self, ty: &Ty) -> Option<String> {
        match self.rc_kind(ty) {
            RcKind::Copy => None,
            RcKind::RcHeap => Some(self.rc_heap_op_name(ty, false)),
            RcKind::Composite => Some(format!("faro_drop_{}", self.c_type_name(ty))),
        }
    }

    /// Returns the C11 `mark_mt` function name for `ty` in hosted mode, or `None` if
    /// `freestanding` is enabled or `ty` is `RcKind::Copy`.
    pub fn mark_mt_fn_name(&self, ty: &Ty) -> Option<String> {
        if self.freestanding {
            return None;
        }
        match self.rc_kind(ty) {
            RcKind::Copy => None,
            RcKind::RcHeap => Some(match ty {
                Ty::Prim(PrimTy::String | PrimTy::Str | PrimTy::StaticStr) | Ty::StrLit => {
                    "faro_str_mark_mt".to_string()
                }
                Ty::Named { name, .. } => match name.as_str() {
                    "String" | "str" => "faro_str_mark_mt".to_string(),
                    "Vec" | "Bytes" => "faro_vec_mark_mt".to_string(),
                    "StringBuilder" => "faro_sb_mark_mt".to_string(),
                    "Map" => "faro_map_mark_mt".to_string(),
                    "Store" => "faro_store_mark_mt".to_string(),
                    _ => format!("faro_mark_mt_{}", self.c_type_name(ty)),
                },
                _ => format!("faro_mark_mt_{}", self.c_type_name(ty)),
            }),
            RcKind::Composite => Some(format!("faro_mark_mt_{}", self.c_type_name(ty))),
        }
    }

    fn rc_heap_op_name(&self, ty: &Ty, is_dup: bool) -> String {
        let verb = if is_dup { "dup" } else { "drop" };
        match ty {
            Ty::Prim(PrimTy::String | PrimTy::Str | PrimTy::StaticStr) | Ty::StrLit => {
                format!("faro_str_{verb}")
            }
            Ty::Named { name, .. } => match name.as_str() {
                "String" | "str" => format!("faro_str_{verb}"),
                "Vec" | "Bytes" => format!("faro_vec_{verb}"),
                "StringBuilder" => format!("faro_sb_{verb}"),
                "Map" => format!("faro_map_{verb}"),
                "Store" => format!("faro_store_{verb}"),
                _ => format!("faro_{verb}_{}", self.c_type_name(ty)),
            },
            _ => format!("faro_{verb}_{}", self.c_type_name(ty)),
        }
    }

    fn is_builtin_scalar_or_rt_key(&self, key: &str) -> bool {
        key.starts_with("prim:") || key.starts_with("rt:")
    }

    fn canonical_key(&self, ty: &Ty) -> String {
        match ty {
            Ty::Prim(p) => match p {
                PrimTy::Unit | PrimTy::Never => "prim:unit".to_string(),
                PrimTy::Bool => "prim:bool".to_string(),
                PrimTy::Char => "prim:char".to_string(),
                PrimTy::I8 => "prim:i8".to_string(),
                PrimTy::I16 => "prim:i16".to_string(),
                PrimTy::I32 => "prim:i32".to_string(),
                PrimTy::I64 => "prim:i64".to_string(),
                PrimTy::Isize => "prim:isize".to_string(),
                PrimTy::U8 => "prim:u8".to_string(),
                PrimTy::U16 => "prim:u16".to_string(),
                PrimTy::U32 => "prim:u32".to_string(),
                PrimTy::U64 => "prim:u64".to_string(),
                PrimTy::Usize => "prim:usize".to_string(),
                PrimTy::F32 => "prim:f32".to_string(),
                PrimTy::F64 => "prim:f64".to_string(),
                PrimTy::String | PrimTy::Str | PrimTy::StaticStr => "prim:str".to_string(),
            },
            Ty::IntVar => "prim:i64".to_string(),
            Ty::FloatVar => "prim:f64".to_string(),
            Ty::StrLit => "prim:str".to_string(),
            Ty::Error => "prim:unit".to_string(),
            Ty::TypeParam(_) => "prim:type_param".to_string(),
            Ty::Range(inner) => format!("range:{}", self.canonical_key(inner)),
            Ty::Array(elem, len) => format!("arr:{};{len}", self.canonical_key(elem)),
            Ty::Tuple(elems) => {
                if elems.is_empty() {
                    "prim:unit".to_string()
                } else {
                    let parts: Vec<String> = elems.iter().map(|e| self.canonical_key(e)).collect();
                    format!("tup:{}", parts.join(","))
                }
            }
            Ty::Fn { .. } => "decl:closure".to_string(),
            Ty::ErrorUnion(errs) => {
                if errs.is_empty() {
                    "prim:unit".to_string()
                } else {
                    let parts: Vec<&str> = errs.iter().map(String::as_str).collect();
                    format!("err_union:{}", parts.join("|"))
                }
            }
            Ty::Named { name, args } => match name.as_str() {
                "String" | "str" => "prim:str".to_string(),
                "Vec" | "Bytes" => "rt:vec".to_string(),
                "StringBuilder" => "rt:sb".to_string(),
                "Map" => "rt:map".to_string(),
                "Store" => "rt:store".to_string(),
                "Handle" => "rt:handle".to_string(),
                "Slice" | "MutSlice" | "StaticSlice" => "rt:slice".to_string(),
                "Ref" | "Ptr" => match args.first() {
                    Some(inner) => format!("ptr:{}", self.canonical_key(inner)),
                    None => "prim:const_void_ptr".to_string(),
                },
                "MutRef" | "MutPtr" => match args.first() {
                    Some(inner) => format!("mut_ptr:{}", self.canonical_key(inner)),
                    None => "prim:void_ptr".to_string(),
                },
                "Option" => match args.first() {
                    Some(inner) => format!("opt:{}", self.canonical_key(inner)),
                    None => "prim:unit".to_string(),
                },
                "Result" => match (args.first(), args.get(1)) {
                    (Some(ok), Some(err)) => {
                        format!("res:{}|{}", self.canonical_key(ok), self.canonical_key(err))
                    }
                    _ => "prim:unit".to_string(),
                },
                "Shared" => match args.first() {
                    Some(inner) => format!("shared:{}", self.canonical_key(inner)),
                    None => "shared:prim:unit".to_string(),
                },
                "Atomic" => match args.first() {
                    Some(inner) => format!("atomic:{}", self.canonical_key(inner)),
                    None => "atomic:prim:u64".to_string(),
                },
                "Volatile" => match args.first() {
                    Some(inner) => format!("volatile:{}", self.canonical_key(inner)),
                    None => "volatile:prim:u8".to_string(),
                },
                "Mmio" => match args.first() {
                    Some(inner) => format!("mmio:{}", self.canonical_key(inner)),
                    None => "mmio:prim:unit".to_string(),
                },
                "Signal" => match args.first() {
                    Some(inner) => format!("signal:{}", self.canonical_key(inner)),
                    None => "signal:prim:unit".to_string(),
                },
                "PanicInfo" => "rt:panic_info".to_string(),
                "View" => "decl:view".to_string(),
                "TaskScope" => "rt:task_scope".to_string(),
                _ => format!("user:{name}"),
            },
        }
    }

    fn type_expr_label(&self, ty: &Ty) -> String {
        match ty {
            Ty::Prim(p) => match p {
                PrimTy::Unit | PrimTy::Never => "FaroUnit".to_string(),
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
                PrimTy::String | PrimTy::Str | PrimTy::StaticStr => "FaroStr".to_string(),
            },
            Ty::IntVar => "i64".to_string(),
            Ty::FloatVar => "f64".to_string(),
            Ty::StrLit => "FaroStr".to_string(),
            Ty::Error => "FaroUnit".to_string(),
            Ty::TypeParam(_) => "TypeParam".to_string(),
            Ty::Range(inner) => format!("Range<{}>", self.type_expr_label(inner)),
            Ty::Array(elem, len) => format!("Array<{};{len}>", self.type_expr_label(elem)),
            Ty::Tuple(elems) => {
                if elems.is_empty() {
                    "FaroUnit".to_string()
                } else {
                    let parts: Vec<String> =
                        elems.iter().map(|e| self.type_expr_label(e)).collect();
                    format!("Tuple<{}>", parts.join(","))
                }
            }
            Ty::Fn { .. } => "FaroClosure".to_string(),
            Ty::ErrorUnion(errs) => {
                if errs.is_empty() {
                    "FaroUnit".to_string()
                } else {
                    let parts: Vec<&str> = errs.iter().map(String::as_str).collect();
                    format!("ErrorUnion<{}>", parts.join("|"))
                }
            }
            Ty::Named { name, args } => match name.as_str() {
                "String" | "str" => "FaroStr".to_string(),
                "Vec" | "Bytes" => "FaroVec".to_string(),
                "StringBuilder" => "FaroStringBuilder".to_string(),
                "Map" => "FaroMap".to_string(),
                "Store" => "FaroStore".to_string(),
                "Handle" => "FaroHandle".to_string(),
                "Slice" | "MutSlice" | "StaticSlice" => "FaroSlice".to_string(),
                "Ref" | "Ptr" => match args.first() {
                    Some(inner) => format!("Ptr<{}>", self.type_expr_label(inner)),
                    None => "Ptr<void>".to_string(),
                },
                "MutRef" | "MutPtr" => match args.first() {
                    Some(inner) => format!("MutPtr<{}>", self.type_expr_label(inner)),
                    None => "MutPtr<void>".to_string(),
                },
                "Option" => match args.first() {
                    Some(inner) => format!("Option<{}>", self.type_expr_label(inner)),
                    None => "FaroUnit".to_string(),
                },
                "Result" => match (args.first(), args.get(1)) {
                    (Some(ok), Some(err)) => format!(
                        "Result<{},{}>",
                        self.type_expr_label(ok),
                        self.type_expr_label(err)
                    ),
                    _ => "FaroUnit".to_string(),
                },
                "Shared" => match args.first() {
                    Some(inner) => format!("Shared<{}>", self.type_expr_label(inner)),
                    None => "Shared<FaroUnit>".to_string(),
                },
                "Atomic" => match args.first() {
                    Some(inner) => format!("Atomic<{}>", self.type_expr_label(inner)),
                    None => "Atomic<u64>".to_string(),
                },
                "Volatile" => match args.first() {
                    Some(inner) => format!("Volatile<{}>", self.type_expr_label(inner)),
                    None => "Volatile<u8>".to_string(),
                },
                "Mmio" => match args.first() {
                    Some(inner) => format!("Mmio<{}>", self.type_expr_label(inner)),
                    None => "Mmio<FaroUnit>".to_string(),
                },
                "Signal" => match args.first() {
                    Some(inner) => format!("Signal<{}>", self.type_expr_label(inner)),
                    None => "Signal<FaroUnit>".to_string(),
                },
                "View" => "FaroView".to_string(),
                "TaskScope" => "FaroTaskScope".to_string(),
                _ => name.clone(),
            },
        }
    }

    fn c_type_name(&self, ty: &Ty) -> String {
        match ty {
            Ty::Prim(p) => match p {
                PrimTy::Unit | PrimTy::Never => "FaroUnit".to_string(),
                PrimTy::Bool => "bool".to_string(),
                PrimTy::Char => "uint32_t".to_string(),
                PrimTy::I8 => "int8_t".to_string(),
                PrimTy::I16 => "int16_t".to_string(),
                PrimTy::I32 => "int32_t".to_string(),
                PrimTy::I64 => "int64_t".to_string(),
                PrimTy::Isize => "intptr_t".to_string(),
                PrimTy::U8 => "uint8_t".to_string(),
                PrimTy::U16 => "uint16_t".to_string(),
                PrimTy::U32 => "uint32_t".to_string(),
                PrimTy::U64 => "uint64_t".to_string(),
                PrimTy::Usize => "size_t".to_string(),
                PrimTy::F32 => "float".to_string(),
                PrimTy::F64 => "double".to_string(),
                PrimTy::String | PrimTy::Str | PrimTy::StaticStr => "FaroStr".to_string(),
            },
            Ty::IntVar => "int64_t".to_string(),
            Ty::FloatVar => "double".to_string(),
            Ty::StrLit => "FaroStr".to_string(),
            Ty::Error => "FaroUnit".to_string(),
            Ty::TypeParam(_) => "void *".to_string(),
            Ty::Range(_) | Ty::Array(_, _) => mangle_type_name(&self.type_expr_label(ty)),
            Ty::Tuple(elems) => {
                if elems.is_empty() {
                    "FaroUnit".to_string()
                } else {
                    mangle_type_name(&self.type_expr_label(ty))
                }
            }
            Ty::Fn { .. } => "FaroClosure".to_string(),
            Ty::ErrorUnion(errs) => {
                if errs.is_empty() {
                    "FaroUnit".to_string()
                } else {
                    mangle_type_name(&self.type_expr_label(ty))
                }
            }
            Ty::Named { name, args } => match name.as_str() {
                "String" | "str" => "FaroStr".to_string(),
                "Vec" | "Bytes" => "FaroVec".to_string(),
                "StringBuilder" => "FaroStringBuilder".to_string(),
                "Map" => "FaroMap".to_string(),
                "Store" => "FaroStore".to_string(),
                "Handle" => "FaroHandle".to_string(),
                "Slice" | "MutSlice" | "StaticSlice" => "FaroSlice".to_string(),
                "Ref" | "Ptr" => match args.first() {
                    Some(inner) => format!("{} const *", self.c_type_name(inner)),
                    None => "void const *".to_string(),
                },
                "MutRef" | "MutPtr" => match args.first() {
                    Some(inner) => format!("{} *", self.c_type_name(inner)),
                    None => "void *".to_string(),
                },
                "Option" => {
                    if args.is_empty() {
                        "FaroUnit".to_string()
                    } else {
                        mangle_type_name(&self.type_expr_label(ty))
                    }
                }
                "Result" => {
                    if args.len() < 2 {
                        "FaroUnit".to_string()
                    } else {
                        mangle_type_name(&self.type_expr_label(ty))
                    }
                }
                "Shared" | "Atomic" | "Signal" => mangle_type_name(&self.type_expr_label(ty)),
                "Volatile" => match args.first() {
                    Some(inner) => format!("volatile {}", self.c_type_name(inner)),
                    None => "volatile uint8_t".to_string(),
                },
                "Mmio" => match args.first() {
                    Some(inner) => format!("{} *", self.c_type_name(inner)),
                    None => "void *".to_string(),
                },
                "PanicInfo" => "FaroPanicInfo".to_string(),
                "View" => "FaroView".to_string(),
                "TaskScope" => "FaroTaskScope *".to_string(),
                _ => {
                    if self.repr_c_structs.contains(name) {
                        mangle_c_export_name(name)
                    } else {
                        mangle_type_name(name)
                    }
                }
            },
        }
    }

    fn register_ty(&mut self, ty: &Ty) {
        if let Ty::Fn { params, ret, .. } = ty {
            self.decls
                .entry("decl:closure".to_string())
                .or_insert_with(|| TypeDeclKind::Closure {
                    c_name: "FaroClosure".to_string(),
                });
            for (_, p) in params {
                self.register_ty(p);
            }
            self.register_ty(&ret.ty);
            return;
        }

        let key = self.canonical_key(ty);
        if self.decls.contains_key(&key) {
            return;
        }

        match ty {
            Ty::Prim(_) | Ty::IntVar | Ty::FloatVar | Ty::StrLit | Ty::Error | Ty::TypeParam(_) => {
            }
            Ty::Range(inner) => {
                self.register_ty(inner);
                let decl = TypeDeclKind::Range {
                    c_name: self.c_type_name(ty),
                    inner: (**inner).clone(),
                    rc_kind: self.rc_kind(ty),
                };
                self.decls.insert(key, decl);
            }
            Ty::Array(elem, len) => {
                self.register_ty(elem);
                let decl = TypeDeclKind::Array {
                    c_name: self.c_type_name(ty),
                    elem: (**elem).clone(),
                    len: *len,
                    rc_kind: self.rc_kind(ty),
                };
                self.decls.insert(key, decl);
            }
            Ty::Tuple(elems) => {
                if elems.is_empty() {
                    return;
                }
                for e in elems {
                    self.register_ty(e);
                }
                let decl = TypeDeclKind::Tuple {
                    c_name: self.c_type_name(ty),
                    elems: elems.clone(),
                    rc_kind: self.rc_kind(ty),
                };
                self.decls.insert(key, decl);
            }
            Ty::Fn { .. } => {}
            Ty::ErrorUnion(errs) => {
                if errs.is_empty() {
                    return;
                }
                let err_vec: Vec<String> = errs.iter().cloned().collect();
                for ename in &err_vec {
                    self.register_ty(&Ty::Named {
                        name: ename.clone(),
                        args: Vec::new(),
                    });
                }
                let decl = TypeDeclKind::ErrorUnion {
                    c_name: self.c_type_name(ty),
                    errs: err_vec,
                    rc_kind: self.rc_kind(ty),
                };
                self.decls.insert(key, decl);
            }
            Ty::Named { name, args } => match name.as_str() {
                "String" | "str" | "Bytes" | "Handle" | "StringBuilder" => {}
                "Vec" | "Map" | "Store" | "Slice" | "MutSlice" | "StaticSlice" => {
                    for a in args {
                        self.register_ty(a);
                    }
                }
                "Ref" | "MutRef" | "Ptr" | "MutPtr" => {
                    if let Some(inner) = args.first() {
                        self.register_ty(inner);
                    }
                }
                "Option" => {
                    if let Some(inner) = args.first() {
                        self.register_ty(inner);
                        let decl = TypeDeclKind::Option {
                            c_name: self.c_type_name(ty),
                            inner: inner.clone(),
                            rc_kind: self.rc_kind(ty),
                        };
                        self.decls.insert(key, decl);
                    }
                }
                "Result" => {
                    if let (Some(ok), Some(err)) = (args.first(), args.get(1)) {
                        self.register_ty(ok);
                        self.register_ty(err);
                        let decl = TypeDeclKind::Result {
                            c_name: self.c_type_name(ty),
                            ok: ok.clone(),
                            err: err.clone(),
                            rc_kind: self.rc_kind(ty),
                        };
                        self.decls.insert(key, decl);
                    }
                }
                "Shared" => {
                    let c_name = self.c_type_name(ty);
                    let inner = args.first().cloned();
                    self.decls
                        .insert(key, TypeDeclKind::Shared { c_name, inner });
                    if let Some(inner) = args.first() {
                        self.register_ty(inner);
                    }
                }
                "Atomic" => {
                    let inner = args.first().cloned().unwrap_or(Ty::Prim(PrimTy::U64));
                    self.register_ty(&inner);
                    let decl = TypeDeclKind::Atomic {
                        c_name: self.c_type_name(ty),
                        inner,
                    };
                    self.decls.insert(key, decl);
                }
                "Volatile" => {
                    if let Some(inner) = args.first() {
                        self.register_ty(inner);
                    }
                }
                "Mmio" => {
                    if let Some(inner) = args.first() {
                        self.register_ty(inner);
                    }
                }
                "Signal" => {
                    let c_name = self.c_type_name(ty);
                    self.decls.insert(key, TypeDeclKind::Signal { c_name });
                    if let Some(inner) = args.first() {
                        self.register_ty(inner);
                    }
                }
                "View" => {
                    self.decls.insert(
                        key,
                        TypeDeclKind::View {
                            c_name: "FaroView".to_string(),
                        },
                    );
                }
                "TaskScope" => {
                    // Mapped directly to `FaroTaskScope *` from faro_rt.h.
                }
                _ => {
                    if let Some(sdef) = self.user_structs.get(name).cloned() {
                        let c_name = self.c_type_name(ty);
                        let rc_kind = self.rc_kind(ty);
                        self.decls.insert(
                            key.clone(),
                            TypeDeclKind::Struct {
                                c_name,
                                fields: sdef.fields.clone(),
                                rc_kind,
                                is_packed: sdef.is_packed,
                                align: sdef.align,
                            },
                        );
                        for (_, fty) in &sdef.fields {
                            self.register_ty(fty);
                        }
                    } else if let Some((variants, payloads)) = self.user_enums.get(name).cloned() {
                        let c_name = self.c_type_name(ty);
                        let has_payload = variants
                            .iter()
                            .any(|v| payloads.get(v).is_some_and(|tys| !tys.is_empty()));
                        if !has_payload {
                            self.decls
                                .insert(key, TypeDeclKind::UnitEnum { c_name, variants });
                        } else {
                            let rc_kind = self.rc_kind(ty);
                            let var_list: Vec<(String, Vec<Ty>)> = variants
                                .iter()
                                .map(|v| (v.clone(), payloads.get(v).cloned().unwrap_or_default()))
                                .collect();
                            self.decls.insert(
                                key,
                                TypeDeclKind::TaggedEnum {
                                    c_name,
                                    variants: var_list.clone(),
                                    rc_kind,
                                },
                            );
                            for (_, tys) in var_list {
                                for pty in tys {
                                    self.register_ty(&pty);
                                }
                            }
                        }
                    } else if name == "AllocErr" {
                        self.decls.insert(
                            key,
                            TypeDeclKind::UnitEnum {
                                c_name: mangle_type_name("AllocErr"),
                                variants: vec!["OutOfMemory".to_string()],
                            },
                        );
                    } else if name == "IoErr" {
                        self.decls.insert(
                            key,
                            TypeDeclKind::UnitEnum {
                                c_name: mangle_type_name("IoErr"),
                                variants: vec![
                                    "NotFound".to_string(),
                                    "PermissionDenied".to_string(),
                                    "AlreadyExists".to_string(),
                                    "InvalidInput".to_string(),
                                    "Other".to_string(),
                                ],
                            },
                        );
                    } else if name == "ProcessOutput" {
                        let fields = vec![
                            ("code".to_string(), Ty::Prim(PrimTy::I32)),
                            ("stdout".to_string(), Ty::Prim(PrimTy::String)),
                            ("stderr".to_string(), Ty::Prim(PrimTy::String)),
                        ];
                        self.decls.insert(
                            key,
                            TypeDeclKind::Struct {
                                c_name: mangle_type_name("ProcessOutput"),
                                fields: fields.clone(),
                                rc_kind: RcKind::Composite,
                                is_packed: false,
                                align: None,
                            },
                        );
                        for (_, fty) in fields {
                            self.register_ty(&fty);
                        }
                    } else if name == "Ordering" {
                        self.decls.insert(
                            key,
                            TypeDeclKind::UnitEnum {
                                c_name: mangle_type_name("Ordering"),
                                variants: vec![
                                    "Relaxed".to_string(),
                                    "Acquire".to_string(),
                                    "Release".to_string(),
                                    "AcqRel".to_string(),
                                    "SeqCst".to_string(),
                                ],
                            },
                        );
                    } else if name == "PanicInfo" {
                        // Defined in faro_rt.h and faro_rt_freestanding.h as FaroPanicInfo.
                    } else {
                        // Unknown opaque user type fallback
                        self.decls.insert(
                            key,
                            TypeDeclKind::Struct {
                                c_name: mangle_type_name(name),
                                fields: Vec::new(),
                                rc_kind: RcKind::Copy,
                                is_packed: false,
                                align: None,
                            },
                        );
                    }
                }
            },
        }
    }

    fn value_deps_of_decl(&self, decl: &TypeDeclKind) -> Vec<String> {
        let mut deps = Vec::new();
        let mut push_ty = |ty: &Ty| {
            if let Some(k) = self.by_value_dep_key(ty) {
                deps.push(k);
            }
        };
        match decl {
            TypeDeclKind::Struct { fields, .. } => {
                for (_, fty) in fields {
                    push_ty(fty);
                }
            }
            TypeDeclKind::TaggedEnum { variants, .. } => {
                for (_, tys) in variants {
                    for pty in tys {
                        push_ty(pty);
                    }
                }
            }
            TypeDeclKind::Tuple { elems, .. } => {
                for e in elems {
                    push_ty(e);
                }
            }
            TypeDeclKind::Array { elem, len, .. } => {
                if *len > 0 {
                    push_ty(elem);
                }
            }
            TypeDeclKind::Option { inner, .. } => push_ty(inner),
            TypeDeclKind::Result { ok, err, .. } => {
                push_ty(ok);
                push_ty(err);
            }
            TypeDeclKind::Range { inner, .. } | TypeDeclKind::Atomic { inner, .. } => {
                push_ty(inner)
            }
            TypeDeclKind::ErrorUnion { errs, .. } => {
                for ename in errs {
                    let ety = Ty::Named {
                        name: ename.clone(),
                        args: Vec::new(),
                    };
                    push_ty(&ety);
                }
            }
            TypeDeclKind::UnitEnum { .. }
            | TypeDeclKind::Shared { .. }
            | TypeDeclKind::Signal { .. }
            | TypeDeclKind::Closure { .. }
            | TypeDeclKind::View { .. } => {}
        }
        deps
    }

    fn by_value_dep_key(&self, ty: &Ty) -> Option<String> {
        match ty {
            Ty::Prim(_) | Ty::IntVar | Ty::FloatVar | Ty::StrLit | Ty::Error | Ty::TypeParam(_) => {
                None
            }
            Ty::Fn { .. } => Some("decl:closure".to_string()),
            Ty::Tuple(elems) if elems.is_empty() => None,
            Ty::ErrorUnion(errs) if errs.is_empty() => None,
            Ty::Named { name, args } => match name.as_str() {
                "String" | "str" | "Bytes" | "Vec" | "Map" | "Store" | "StringBuilder"
                | "Handle" | "Slice" | "MutSlice" | "StaticSlice" | "Ref" | "MutRef" | "Ptr"
                | "MutPtr" | "Mmio" | "PanicInfo" | "TaskScope" => None,
                "Volatile" => args.first().and_then(|inner| self.by_value_dep_key(inner)),
                _ => {
                    let k = self.canonical_key(ty);
                    self.decls.contains_key(&k).then_some(k)
                }
            },
            _ => {
                let k = self.canonical_key(ty);
                self.decls.contains_key(&k).then_some(k)
            }
        }
    }

    fn topo_order(&self) -> Result<Vec<String>, String> {
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum State {
            Visiting,
            Visited,
        }

        fn dfs(
            reg: &CTypeRegistry,
            key: &str,
            state: &mut HashMap<String, State>,
            stack: &mut Vec<String>,
            out: &mut Vec<String>,
        ) -> Result<(), String> {
            match state.get(key) {
                Some(State::Visited) => return Ok(()),
                Some(State::Visiting) => {
                    let cycle_start = stack.iter().position(|k| k == key).unwrap_or(0);
                    let cycle_names: Vec<&str> = stack[cycle_start..]
                        .iter()
                        .chain(std::iter::once(&key.to_string()))
                        .filter_map(|k| reg.decls.get(k).map(TypeDeclKind::c_name))
                        .collect();
                    return Err(format!(
                        "recursive by-value C11 layout cycle detected: {}",
                        cycle_names.join(" -> ")
                    ));
                }
                None => {}
            }

            state.insert(key.to_string(), State::Visiting);
            stack.push(key.to_string());
            if let Some(decl) = reg.decls.get(key) {
                for dep in reg.value_deps_of_decl(decl) {
                    dfs(reg, &dep, state, stack, out)?;
                }
            }
            stack.pop();
            state.insert(key.to_string(), State::Visited);
            out.push(key.to_string());
            Ok(())
        }

        let mut state = HashMap::new();
        let mut stack = Vec::new();
        let mut out = Vec::with_capacity(self.decls.len());
        for key in self.decls.keys() {
            dfs(self, key, &mut state, &mut stack, &mut out)?;
        }
        Ok(out)
    }

    /// Emits topologically sorted C11 `typedef` declarations and `static inline` `dup`/`drop`
    /// helpers for all `RcKind::Composite` types.
    ///
    /// Emits zero `dup`/`drop` helpers for `RcKind::Copy` types and preserves `@repr(C)` structs
    /// with exact field names and ordering.
    pub fn emit_decls(&self) -> String {
        let mut out = String::from("/* Generated by faro-c11 type layout emitter */\n\n");
        let order = self
            .topo_order()
            .unwrap_or_else(|_| self.decls.keys().cloned().collect());

        // 1. Unit-only enums first (no dependencies, cannot be forward-declared in C11).
        for key in &order {
            if let Some(TypeDeclKind::UnitEnum { c_name, variants }) = self.decls.get(key) {
                self.emit_unit_enum(&mut out, c_name, variants);
            }
        }

        // 2. Forward declarations for all struct-backed types.
        let mut emitted_fwd = false;
        for key in &order {
            if let Some(decl) = self.decls.get(key) {
                if decl.is_struct_backed() {
                    let c_name = decl.c_name();
                    let _ = writeln!(out, "typedef struct {c_name} {c_name};");
                    emitted_fwd = true;
                }
            }
        }
        if emitted_fwd {
            out.push('\n');
        }

        // 3. Full struct/union definitions in topological dependency order.
        for key in &order {
            if let Some(decl) = self.decls.get(key) {
                if !decl.is_unit_enum() {
                    self.emit_decl_body(&mut out, decl);
                }
            }
        }

        // 4. Prototypes for generated Composite dup/drop helpers.
        let composite_keys: Vec<&String> = order
            .iter()
            .filter(|k| {
                self.decls
                    .get(*k)
                    .is_some_and(|d| d.rc_kind() == RcKind::Composite)
            })
            .collect();

        if !composite_keys.is_empty() {
            out.push_str(
                "#ifndef FARO_MAYBE_UNUSED\n\
                 #if defined(__GNUC__) || defined(__clang__)\n\
                 #define FARO_MAYBE_UNUSED __attribute__((unused))\n\
                 #else\n\
                 #define FARO_MAYBE_UNUSED\n\
                 #endif\n\
                 #endif\n\n",
            );
            for key in &composite_keys {
                let c_name = self.decls[*key].c_name();
                let _ = writeln!(
                    out,
                    "FARO_MAYBE_UNUSED static inline {c_name} faro_dup_{c_name}({c_name} v);"
                );
                let _ = writeln!(
                    out,
                    "FARO_MAYBE_UNUSED static inline void faro_drop_{c_name}({c_name} v);"
                );
                if !self.freestanding {
                    let _ = writeln!(
                        out,
                        "FARO_MAYBE_UNUSED static inline void faro_mark_mt_{c_name}({c_name} v);"
                    );
                }
            }
            out.push('\n');

            for key in &composite_keys {
                let decl = &self.decls[*key];
                self.emit_rc_helpers(&mut out, decl);
            }
        }

        out
    }

    fn emit_unit_enum(&self, out: &mut String, c_name: &str, variants: &[String]) {
        let _ = writeln!(out, "typedef enum {c_name} {{");
        if variants.is_empty() {
            let _ = writeln!(out, "    {c_name}_V__empty = 0");
        } else {
            for (idx, var) in variants.iter().enumerate() {
                let comma = if idx + 1 < variants.len() { "," } else { "" };
                let v_ident = mangle_ident(var);
                let _ = writeln!(out, "    {c_name}_V_{v_ident} = {idx}{comma}");
            }
        }
        let _ = writeln!(out, "}} {c_name};\n");
    }

    fn emit_decl_body(&self, out: &mut String, decl: &TypeDeclKind) {
        match decl {
            TypeDeclKind::UnitEnum { .. } => {}
            TypeDeclKind::Struct {
                c_name,
                fields,
                is_packed,
                align,
                ..
            } => {
                let mut attrs = String::new();
                if *is_packed {
                    attrs.push_str(" __attribute__((packed))");
                }
                if let Some(n) = align {
                    let _ = write!(attrs, " __attribute__((aligned({n})))");
                }
                let _ = writeln!(out, "typedef struct{attrs} {c_name} {{");
                if fields.is_empty() {
                    let _ = writeln!(out, "    uint8_t _empty;");
                } else {
                    for (fname, fty) in fields {
                        let c_field = mangle_field_name(fname);
                        let c_fty = self.c_type_name(fty);
                        let _ = writeln!(out, "    {c_fty} {c_field};");
                    }
                }
                let _ = writeln!(out, "}} {c_name};\n");
            }
            TypeDeclKind::TaggedEnum {
                c_name, variants, ..
            } => {
                let _ = writeln!(out, "enum {{");
                for (idx, (var, _)) in variants.iter().enumerate() {
                    let comma = if idx + 1 < variants.len() { "," } else { "" };
                    let v_ident = mangle_ident(var);
                    let _ = writeln!(out, "    {c_name}_TAG_{v_ident} = {idx}{comma}");
                }
                let _ = writeln!(out, "}};");
                let _ = writeln!(out, "typedef struct {c_name} {{");
                let _ = writeln!(out, "    uint32_t tag;");
                let _ = writeln!(out, "    union {{");
                let has_unit = variants.iter().any(|(_, tys)| tys.is_empty());
                if has_unit || variants.is_empty() {
                    let _ = writeln!(out, "        uint8_t faro_unit_empty;");
                }
                for (var, tys) in variants {
                    if tys.is_empty() {
                        continue;
                    }
                    let v_field = mangle_field_name(var);
                    let _ = writeln!(out, "        struct {{");
                    for (idx, pty) in tys.iter().enumerate() {
                        let c_pty = self.c_type_name(pty);
                        let _ = writeln!(out, "            {c_pty} f{idx};");
                    }
                    let _ = writeln!(out, "        }} {v_field};");
                }
                let _ = writeln!(out, "    }} u;");
                let _ = writeln!(out, "}} {c_name};\n");
            }
            TypeDeclKind::Tuple { c_name, elems, .. } => {
                let _ = writeln!(out, "typedef struct {c_name} {{");
                for (idx, ety) in elems.iter().enumerate() {
                    let c_ety = self.c_type_name(ety);
                    let _ = writeln!(out, "    {c_ety} f{idx};");
                }
                let _ = writeln!(out, "}} {c_name};\n");
            }
            TypeDeclKind::Array {
                c_name, elem, len, ..
            } => {
                let _ = writeln!(out, "typedef struct {c_name} {{");
                if *len == 0 {
                    let _ = writeln!(out, "    uint8_t _empty;");
                } else {
                    let c_ety = self.c_type_name(elem);
                    let _ = writeln!(out, "    {c_ety} data[{len}];");
                }
                let _ = writeln!(out, "}} {c_name};\n");
            }
            TypeDeclKind::Option { c_name, inner, .. } => {
                let c_inner = self.c_type_name(inner);
                let _ = writeln!(out, "typedef struct {c_name} {{");
                let _ = writeln!(out, "    bool is_some;");
                let _ = writeln!(out, "    {c_inner} value;");
                let _ = writeln!(out, "}} {c_name};\n");
            }
            TypeDeclKind::Result {
                c_name, ok, err, ..
            } => {
                let c_ok = self.c_type_name(ok);
                let c_err = self.c_type_name(err);
                let _ = writeln!(out, "typedef struct {c_name} {{");
                let _ = writeln!(out, "    bool is_ok;");
                let _ = writeln!(out, "    union {{");
                let _ = writeln!(out, "        {c_ok} ok;");
                let _ = writeln!(out, "        {c_err} err;");
                let _ = writeln!(out, "    }} u;");
                let _ = writeln!(out, "}} {c_name};\n");
            }
            TypeDeclKind::Range { c_name, inner, .. } => {
                let c_inner = self.c_type_name(inner);
                let _ = writeln!(out, "typedef struct {c_name} {{");
                let _ = writeln!(out, "    {c_inner} start;");
                let _ = writeln!(out, "    {c_inner} end;");
                let _ = writeln!(out, "}} {c_name};\n");
            }
            TypeDeclKind::ErrorUnion { c_name, errs, .. } => {
                let _ = writeln!(out, "enum {{");
                for (idx, ename) in errs.iter().enumerate() {
                    let comma = if idx + 1 < errs.len() { "," } else { "" };
                    let e_ident = mangle_ident(ename);
                    let _ = writeln!(out, "    {c_name}_TAG_{e_ident} = {idx}{comma}");
                }
                let _ = writeln!(out, "}};");
                let _ = writeln!(out, "typedef struct {c_name} {{");
                let _ = writeln!(out, "    uint32_t tag;");
                let _ = writeln!(out, "    union {{");
                for ename in errs {
                    let ety = Ty::Named {
                        name: ename.clone(),
                        args: Vec::new(),
                    };
                    let c_ety = self.c_type_name(&ety);
                    let e_field = mangle_field_name(ename);
                    let _ = writeln!(out, "        {c_ety} {e_field};");
                }
                let _ = writeln!(out, "    }} u;");
                let _ = writeln!(out, "}} {c_name};\n");
            }
            TypeDeclKind::Shared { c_name, .. } => {
                let _ = writeln!(out, "typedef struct {c_name} {{");
                let _ = writeln!(out, "    void *ptr;");
                let _ = writeln!(out, "}} {c_name};\n");
            }
            TypeDeclKind::Atomic { c_name, inner } => {
                let c_inner = self.c_type_name(inner);
                let _ = writeln!(out, "typedef _Atomic({c_inner}) {c_name};\n");
            }
            TypeDeclKind::Signal { c_name } => {
                let _ = writeln!(out, "typedef struct {c_name} {{");
                let _ = writeln!(out, "    uint64_t id;");
                let _ = writeln!(out, "}} {c_name};\n");
            }
            TypeDeclKind::Closure { c_name } => {
                let _ = writeln!(out, "typedef struct {c_name} {{");
                let _ = writeln!(out, "    void (*fn_ptr)(void);");
                let _ = writeln!(out, "    void *env;");
                let _ = writeln!(out, "    void (*mark_mt)(void *);");
                let _ = writeln!(out, "}} {c_name};\n");
            }
            TypeDeclKind::View { c_name } => {
                let _ = writeln!(out, "typedef struct {c_name} {{");
                let _ = writeln!(out, "    void *ptr;");
                let _ = writeln!(out, "}} {c_name};\n");
            }
        }
    }

    fn emit_rc_helpers(&self, out: &mut String, decl: &TypeDeclKind) {
        let c_name = decl.c_name();

        // dup helper
        let _ = writeln!(
            out,
            "FARO_MAYBE_UNUSED static inline {c_name} faro_dup_{c_name}({c_name} v) {{"
        );
        match decl {
            TypeDeclKind::Struct { fields, .. } => {
                for (fname, fty) in fields {
                    if let Some(dup_fn) = self.dup_fn_name(fty) {
                        let f = mangle_field_name(fname);
                        let _ = writeln!(out, "    v.{f} = {dup_fn}(v.{f});");
                    }
                }
            }
            TypeDeclKind::TaggedEnum { variants, .. } => {
                let _ = writeln!(out, "    switch (v.tag) {{");
                for (var, tys) in variants {
                    let non_copy: Vec<(usize, String)> = tys
                        .iter()
                        .enumerate()
                        .filter_map(|(i, pty)| self.dup_fn_name(pty).map(|f| (i, f)))
                        .collect();
                    if non_copy.is_empty() {
                        continue;
                    }
                    let v_tag = mangle_ident(var);
                    let v_field = mangle_field_name(var);
                    let _ = writeln!(out, "        case {c_name}_TAG_{v_tag}:");
                    for (idx, dup_fn) in non_copy {
                        let _ = writeln!(
                            out,
                            "            v.u.{v_field}.f{idx} = {dup_fn}(v.u.{v_field}.f{idx});"
                        );
                    }
                    let _ = writeln!(out, "            break;");
                }
                let _ = writeln!(out, "        default:");
                let _ = writeln!(out, "            break;");
                let _ = writeln!(out, "    }}");
            }
            TypeDeclKind::Tuple { elems, .. } => {
                for (idx, ety) in elems.iter().enumerate() {
                    if let Some(dup_fn) = self.dup_fn_name(ety) {
                        let _ = writeln!(out, "    v.f{idx} = {dup_fn}(v.f{idx});");
                    }
                }
            }
            TypeDeclKind::Array { elem, len, .. } => {
                if *len > 0 {
                    if let Some(dup_fn) = self.dup_fn_name(elem) {
                        let _ = writeln!(out, "    for (size_t i = 0; i < {len}u; i++) {{");
                        let _ = writeln!(out, "        v.data[i] = {dup_fn}(v.data[i]);");
                        let _ = writeln!(out, "    }}");
                    }
                }
            }
            TypeDeclKind::Option { inner, .. } => {
                if let Some(dup_fn) = self.dup_fn_name(inner) {
                    let _ = writeln!(out, "    if (v.is_some) {{");
                    let _ = writeln!(out, "        v.value = {dup_fn}(v.value);");
                    let _ = writeln!(out, "    }}");
                }
            }
            TypeDeclKind::Result { ok, err, .. } => {
                match (self.dup_fn_name(ok), self.dup_fn_name(err)) {
                    (Some(dup_ok), Some(dup_err)) => {
                        let _ = writeln!(out, "    if (v.is_ok) {{");
                        let _ = writeln!(out, "        v.u.ok = {dup_ok}(v.u.ok);");
                        let _ = writeln!(out, "    }} else {{");
                        let _ = writeln!(out, "        v.u.err = {dup_err}(v.u.err);");
                        let _ = writeln!(out, "    }}");
                    }
                    (Some(dup_ok), None) => {
                        let _ = writeln!(out, "    if (v.is_ok) {{");
                        let _ = writeln!(out, "        v.u.ok = {dup_ok}(v.u.ok);");
                        let _ = writeln!(out, "    }}");
                    }
                    (None, Some(dup_err)) => {
                        let _ = writeln!(out, "    if (!v.is_ok) {{");
                        let _ = writeln!(out, "        v.u.err = {dup_err}(v.u.err);");
                        let _ = writeln!(out, "    }}");
                    }
                    (None, None) => {}
                }
            }
            TypeDeclKind::Range { inner, .. } => {
                if let Some(dup_fn) = self.dup_fn_name(inner) {
                    let _ = writeln!(out, "    v.start = {dup_fn}(v.start);");
                    let _ = writeln!(out, "    v.end = {dup_fn}(v.end);");
                }
            }
            TypeDeclKind::ErrorUnion { errs, .. } => {
                let _ = writeln!(out, "    switch (v.tag) {{");
                for ename in errs {
                    let ety = Ty::Named {
                        name: ename.clone(),
                        args: Vec::new(),
                    };
                    if let Some(dup_fn) = self.dup_fn_name(&ety) {
                        let e_tag = mangle_ident(ename);
                        let e_field = mangle_field_name(ename);
                        let _ = writeln!(out, "        case {c_name}_TAG_{e_tag}:");
                        let _ =
                            writeln!(out, "            v.u.{e_field} = {dup_fn}(v.u.{e_field});");
                        let _ = writeln!(out, "            break;");
                    }
                }
                let _ = writeln!(out, "        default:");
                let _ = writeln!(out, "            break;");
                let _ = writeln!(out, "    }}");
            }
            TypeDeclKind::Shared { .. } | TypeDeclKind::View { .. } => {
                let _ = writeln!(out, "    faro_rc_inc(v.ptr);");
            }
            TypeDeclKind::Closure { .. } => {
                let _ = writeln!(out, "    faro_rc_inc(v.env);");
            }
            TypeDeclKind::UnitEnum { .. }
            | TypeDeclKind::Atomic { .. }
            | TypeDeclKind::Signal { .. } => {}
        }
        let _ = writeln!(out, "    return v;");
        let _ = writeln!(out, "}}\n");

        // drop helper
        let _ = writeln!(
            out,
            "FARO_MAYBE_UNUSED static inline void faro_drop_{c_name}({c_name} v) {{"
        );
        match decl {
            TypeDeclKind::Struct { fields, .. } => {
                for (fname, fty) in fields {
                    if let Some(drop_fn) = self.drop_fn_name(fty) {
                        let f = mangle_field_name(fname);
                        let _ = writeln!(out, "    {drop_fn}(v.{f});");
                    }
                }
            }
            TypeDeclKind::TaggedEnum { variants, .. } => {
                let _ = writeln!(out, "    switch (v.tag) {{");
                for (var, tys) in variants {
                    let non_copy: Vec<(usize, String)> = tys
                        .iter()
                        .enumerate()
                        .filter_map(|(i, pty)| self.drop_fn_name(pty).map(|f| (i, f)))
                        .collect();
                    if non_copy.is_empty() {
                        continue;
                    }
                    let v_tag = mangle_ident(var);
                    let v_field = mangle_field_name(var);
                    let _ = writeln!(out, "        case {c_name}_TAG_{v_tag}:");
                    for (idx, drop_fn) in non_copy {
                        let _ = writeln!(out, "            {drop_fn}(v.u.{v_field}.f{idx});");
                    }
                    let _ = writeln!(out, "            break;");
                }
                let _ = writeln!(out, "        default:");
                let _ = writeln!(out, "            break;");
                let _ = writeln!(out, "    }}");
            }
            TypeDeclKind::Tuple { elems, .. } => {
                for (idx, ety) in elems.iter().enumerate() {
                    if let Some(drop_fn) = self.drop_fn_name(ety) {
                        let _ = writeln!(out, "    {drop_fn}(v.f{idx});");
                    }
                }
            }
            TypeDeclKind::Array { elem, len, .. } => {
                if *len == 0 {
                    let _ = writeln!(out, "    (void)v;");
                } else if let Some(drop_fn) = self.drop_fn_name(elem) {
                    let _ = writeln!(out, "    for (size_t i = 0; i < {len}u; i++) {{");
                    let _ = writeln!(out, "        {drop_fn}(v.data[i]);");
                    let _ = writeln!(out, "    }}");
                }
            }
            TypeDeclKind::Option { inner, .. } => {
                if let Some(drop_fn) = self.drop_fn_name(inner) {
                    let _ = writeln!(out, "    if (v.is_some) {{");
                    let _ = writeln!(out, "        {drop_fn}(v.value);");
                    let _ = writeln!(out, "    }}");
                }
            }
            TypeDeclKind::Result { ok, err, .. } => {
                match (self.drop_fn_name(ok), self.drop_fn_name(err)) {
                    (Some(drop_ok), Some(drop_err)) => {
                        let _ = writeln!(out, "    if (v.is_ok) {{");
                        let _ = writeln!(out, "        {drop_ok}(v.u.ok);");
                        let _ = writeln!(out, "    }} else {{");
                        let _ = writeln!(out, "        {drop_err}(v.u.err);");
                        let _ = writeln!(out, "    }}");
                    }
                    (Some(drop_ok), None) => {
                        let _ = writeln!(out, "    if (v.is_ok) {{");
                        let _ = writeln!(out, "        {drop_ok}(v.u.ok);");
                        let _ = writeln!(out, "    }}");
                    }
                    (None, Some(drop_err)) => {
                        let _ = writeln!(out, "    if (!v.is_ok) {{");
                        let _ = writeln!(out, "        {drop_err}(v.u.err);");
                        let _ = writeln!(out, "    }}");
                    }
                    (None, None) => {}
                }
            }
            TypeDeclKind::Range { inner, .. } => {
                if let Some(drop_fn) = self.drop_fn_name(inner) {
                    let _ = writeln!(out, "    {drop_fn}(v.start);");
                    let _ = writeln!(out, "    {drop_fn}(v.end);");
                }
            }
            TypeDeclKind::ErrorUnion { errs, .. } => {
                let _ = writeln!(out, "    switch (v.tag) {{");
                for ename in errs {
                    let ety = Ty::Named {
                        name: ename.clone(),
                        args: Vec::new(),
                    };
                    if let Some(drop_fn) = self.drop_fn_name(&ety) {
                        let e_tag = mangle_ident(ename);
                        let e_field = mangle_field_name(ename);
                        let _ = writeln!(out, "        case {c_name}_TAG_{e_tag}:");
                        let _ = writeln!(out, "            {drop_fn}(v.u.{e_field});");
                        let _ = writeln!(out, "            break;");
                    }
                }
                let _ = writeln!(out, "        default:");
                let _ = writeln!(out, "            break;");
                let _ = writeln!(out, "    }}");
            }
            TypeDeclKind::Shared { .. } | TypeDeclKind::View { .. } => {
                let _ = writeln!(out, "    faro_rc_dec(v.ptr);");
            }
            TypeDeclKind::Closure { .. } => {
                let _ = writeln!(out, "    faro_rc_dec(v.env);");
            }
            TypeDeclKind::UnitEnum { .. }
            | TypeDeclKind::Atomic { .. }
            | TypeDeclKind::Signal { .. } => {}
        }
        let _ = writeln!(out, "}}\n");

        if !self.freestanding {
            // mark_mt helper (hosted mode only)
            let _ = writeln!(
                out,
                "FARO_MAYBE_UNUSED static inline void faro_mark_mt_{c_name}({c_name} v) {{"
            );
            match decl {
                TypeDeclKind::Struct { fields, .. } => {
                    let mut emitted = false;
                    for (fname, fty) in fields {
                        if let Some(mark_fn) = self.mark_mt_fn_name(fty) {
                            let f = mangle_field_name(fname);
                            let _ = writeln!(out, "    {mark_fn}(v.{f});");
                            emitted = true;
                        }
                    }
                    if !emitted {
                        let _ = writeln!(out, "    (void)v;");
                    }
                }
                TypeDeclKind::TaggedEnum { variants, .. } => {
                    let _ = writeln!(out, "    switch (v.tag) {{");
                    for (var, tys) in variants {
                        let non_copy: Vec<(usize, String)> = tys
                            .iter()
                            .enumerate()
                            .filter_map(|(i, pty)| self.mark_mt_fn_name(pty).map(|f| (i, f)))
                            .collect();
                        if non_copy.is_empty() {
                            continue;
                        }
                        let v_tag = mangle_ident(var);
                        let v_field = mangle_field_name(var);
                        let _ = writeln!(out, "        case {c_name}_TAG_{v_tag}:");
                        for (idx, mark_fn) in non_copy {
                            let _ = writeln!(out, "            {mark_fn}(v.u.{v_field}.f{idx});");
                        }
                        let _ = writeln!(out, "            break;");
                    }
                    let _ = writeln!(out, "        default:");
                    let _ = writeln!(out, "            break;");
                    let _ = writeln!(out, "    }}");
                }
                TypeDeclKind::Tuple { elems, .. } => {
                    let mut emitted = false;
                    for (idx, ety) in elems.iter().enumerate() {
                        if let Some(mark_fn) = self.mark_mt_fn_name(ety) {
                            let _ = writeln!(out, "    {mark_fn}(v.f{idx});");
                            emitted = true;
                        }
                    }
                    if !emitted {
                        let _ = writeln!(out, "    (void)v;");
                    }
                }
                TypeDeclKind::Array { elem, len, .. } => {
                    if *len == 0 {
                        let _ = writeln!(out, "    (void)v;");
                    } else if let Some(mark_fn) = self.mark_mt_fn_name(elem) {
                        let _ = writeln!(out, "    for (size_t i = 0; i < {len}u; i++) {{");
                        let _ = writeln!(out, "        {mark_fn}(v.data[i]);");
                        let _ = writeln!(out, "    }}");
                    } else {
                        let _ = writeln!(out, "    (void)v;");
                    }
                }
                TypeDeclKind::Option { inner, .. } => {
                    if let Some(mark_fn) = self.mark_mt_fn_name(inner) {
                        let _ = writeln!(out, "    if (v.is_some) {{");
                        let _ = writeln!(out, "        {mark_fn}(v.value);");
                        let _ = writeln!(out, "    }}");
                    } else {
                        let _ = writeln!(out, "    (void)v;");
                    }
                }
                TypeDeclKind::Result { ok, err, .. } => {
                    match (self.mark_mt_fn_name(ok), self.mark_mt_fn_name(err)) {
                        (Some(mark_ok), Some(mark_err)) => {
                            let _ = writeln!(out, "    if (v.is_ok) {{");
                            let _ = writeln!(out, "        {mark_ok}(v.u.ok);");
                            let _ = writeln!(out, "    }} else {{");
                            let _ = writeln!(out, "        {mark_err}(v.u.err);");
                            let _ = writeln!(out, "    }}");
                        }
                        (Some(mark_ok), None) => {
                            let _ = writeln!(out, "    if (v.is_ok) {{");
                            let _ = writeln!(out, "        {mark_ok}(v.u.ok);");
                            let _ = writeln!(out, "    }}");
                        }
                        (None, Some(mark_err)) => {
                            let _ = writeln!(out, "    if (!v.is_ok) {{");
                            let _ = writeln!(out, "        {mark_err}(v.u.err);");
                            let _ = writeln!(out, "    }}");
                        }
                        (None, None) => {
                            let _ = writeln!(out, "    (void)v;");
                        }
                    }
                }
                TypeDeclKind::Range { inner, .. } => {
                    if let Some(mark_fn) = self.mark_mt_fn_name(inner) {
                        let _ = writeln!(out, "    {mark_fn}(v.start);");
                        let _ = writeln!(out, "    {mark_fn}(v.end);");
                    } else {
                        let _ = writeln!(out, "    (void)v;");
                    }
                }
                TypeDeclKind::ErrorUnion { errs, .. } => {
                    let _ = writeln!(out, "    switch (v.tag) {{");
                    for ename in errs {
                        let ety = Ty::Named {
                            name: ename.clone(),
                            args: Vec::new(),
                        };
                        if let Some(mark_fn) = self.mark_mt_fn_name(&ety) {
                            let e_tag = mangle_ident(ename);
                            let e_field = mangle_field_name(ename);
                            let _ = writeln!(out, "        case {c_name}_TAG_{e_tag}:");
                            let _ = writeln!(out, "            {mark_fn}(v.u.{e_field});");
                            let _ = writeln!(out, "            break;");
                        }
                    }
                    let _ = writeln!(out, "        default:");
                    let _ = writeln!(out, "            break;");
                    let _ = writeln!(out, "    }}");
                }
                TypeDeclKind::Shared { inner, .. } => {
                    let _ = writeln!(out, "    if (v.ptr != NULL) {{");
                    let _ = writeln!(out, "        faro_rc_mark_mt(v.ptr);");
                    if let Some(inner_ty) = inner {
                        if let Some(inner_mark) = self.mark_mt_fn_name(inner_ty) {
                            let inner_c = self.c_type_name(inner_ty);
                            let _ = writeln!(
                                out,
                                "        {inner_mark}(*(const {inner_c} *)faro_shared_get(v.ptr));"
                            );
                        }
                    }
                    let _ = writeln!(out, "    }}");
                }
                TypeDeclKind::View { .. } => {
                    let _ = writeln!(out, "    faro_rc_mark_mt(v.ptr);");
                }
                TypeDeclKind::Closure { .. } => {
                    let _ = writeln!(out, "    if (v.mark_mt != NULL) {{");
                    let _ = writeln!(out, "        v.mark_mt(v.env);");
                    let _ = writeln!(out, "    }} else if (v.env != NULL) {{");
                    let _ = writeln!(out, "        faro_rc_mark_mt(v.env);");
                    let _ = writeln!(out, "    }}");
                }
                TypeDeclKind::UnitEnum { .. }
                | TypeDeclKind::Atomic { .. }
                | TypeDeclKind::Signal { .. } => {
                    let _ = writeln!(out, "    (void)v;");
                }
            }
            let _ = writeln!(out, "}}\n");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_struct(name: &str, is_repr_c: bool, fields: Vec<(&str, Ty)>) -> MirStructDef {
        MirStructDef {
            name: name.to_string(),
            module_id: "test.faro".to_string(),
            is_pub: true,
            fields: fields
                .into_iter()
                .map(|(n, t)| (n.to_string(), t))
                .collect(),
            is_unique: false,
            is_repr_c,
            is_packed: false,
            align: None,
            invariants: Vec::new(),
            discard_fn: None,
        }
    }

    #[test]
    fn maps_primitives_and_runtime_rc_kinds() {
        let mut reg = CTypeRegistry::new();
        assert_eq!(reg.c_type(&Ty::Prim(PrimTy::Unit)), "FaroUnit");
        assert_eq!(reg.rc_kind(&Ty::Prim(PrimTy::Unit)), RcKind::Copy);
        assert_eq!(reg.c_type(&Ty::Prim(PrimTy::Bool)), "bool");
        assert_eq!(reg.c_type(&Ty::Prim(PrimTy::Char)), "uint32_t");
        assert_eq!(reg.c_type(&Ty::Prim(PrimTy::I8)), "int8_t");
        assert_eq!(reg.c_type(&Ty::Prim(PrimTy::I16)), "int16_t");
        assert_eq!(reg.c_type(&Ty::Prim(PrimTy::I32)), "int32_t");
        assert_eq!(reg.c_type(&Ty::Prim(PrimTy::I64)), "int64_t");
        assert_eq!(reg.c_type(&Ty::Prim(PrimTy::Isize)), "intptr_t");
        assert_eq!(reg.c_type(&Ty::Prim(PrimTy::U8)), "uint8_t");
        assert_eq!(reg.c_type(&Ty::Prim(PrimTy::U16)), "uint16_t");
        assert_eq!(reg.c_type(&Ty::Prim(PrimTy::U32)), "uint32_t");
        assert_eq!(reg.c_type(&Ty::Prim(PrimTy::U64)), "uint64_t");
        assert_eq!(reg.c_type(&Ty::Prim(PrimTy::Usize)), "size_t");
        assert_eq!(reg.c_type(&Ty::Prim(PrimTy::F32)), "float");
        assert_eq!(reg.c_type(&Ty::Prim(PrimTy::F64)), "double");

        let s_ty = Ty::Prim(PrimTy::String);
        assert_eq!(reg.c_type(&s_ty), "FaroStr");
        assert_eq!(reg.rc_kind(&s_ty), RcKind::RcHeap);
        assert_eq!(reg.dup_fn_name(&s_ty).as_deref(), Some("faro_str_dup"));
        assert_eq!(reg.drop_fn_name(&s_ty).as_deref(), Some("faro_str_drop"));

        let vec_ty = Ty::Named {
            name: "Vec".into(),
            args: vec![Ty::Prim(PrimTy::I64)],
        };
        assert_eq!(reg.c_type(&vec_ty), "FaroVec");
        assert_eq!(reg.rc_kind(&vec_ty), RcKind::RcHeap);
        assert_eq!(reg.dup_fn_name(&vec_ty).as_deref(), Some("faro_vec_dup"));
        assert_eq!(reg.drop_fn_name(&vec_ty).as_deref(), Some("faro_vec_drop"));

        let slice_ty = Ty::Named {
            name: "Slice".into(),
            args: vec![Ty::Prim(PrimTy::U8)],
        };
        assert_eq!(reg.c_type(&slice_ty), "FaroSlice");
        assert_eq!(reg.rc_kind(&slice_ty), RcKind::Copy);
        assert_eq!(reg.dup_fn_name(&slice_ty), None);

        let handle_ty = Ty::Named {
            name: "Handle".into(),
            args: vec![Ty::Prim(PrimTy::I64)],
        };
        assert_eq!(reg.c_type(&handle_ty), "FaroHandle");
        assert_eq!(reg.rc_kind(&handle_ty), RcKind::Copy);
    }

    #[test]
    fn preserves_repr_c_and_topologically_orders_dependencies() {
        let mut prog = MirProgram::new();
        // Outer references Inner (alphabetically Outer < Inner, so topo sort must reorder!).
        prog.structs.insert(
            "Outer".into(),
            mk_struct(
                "Outer",
                false,
                vec![
                    (
                        "inner",
                        Ty::Named {
                            name: "Inner".into(),
                            args: vec![],
                        },
                    ),
                    ("count", Ty::Prim(PrimTy::U64)),
                ],
            ),
        );
        prog.structs.insert(
            "Inner".into(),
            mk_struct("Inner", false, vec![("label", Ty::Prim(PrimTy::String))]),
        );
        prog.structs.insert(
            "Header".into(),
            mk_struct(
                "Header",
                true,
                vec![
                    ("magic", Ty::Prim(PrimTy::U32)),
                    ("len", Ty::Prim(PrimTy::U64)),
                ],
            ),
        );

        let reg = CTypeRegistry::from_program(&prog).expect("valid types");
        assert_eq!(
            reg.rc_kind(&Ty::Named {
                name: "Header".into(),
                args: vec![]
            }),
            RcKind::Copy
        );
        assert_eq!(
            reg.rc_kind(&Ty::Named {
                name: "Inner".into(),
                args: vec![]
            }),
            RcKind::Composite
        );
        assert_eq!(
            reg.rc_kind(&Ty::Named {
                name: "Outer".into(),
                args: vec![]
            }),
            RcKind::Composite
        );

        let decls = reg.emit_decls();
        let inner_pos = decls.find("typedef struct FaroT_Inner {").unwrap();
        let outer_pos = decls.find("typedef struct FaroT_Outer {").unwrap();
        assert!(
            inner_pos < outer_pos,
            "Inner must be emitted before Outer:\n{decls}"
        );
        assert!(decls.contains(
            "typedef struct Header {\n    uint32_t magic;\n    uint64_t len;\n} Header;"
        ));
        assert!(!decls.contains("faro_dup_Header"));
        assert!(!decls.contains("faro_drop_Header"));
        assert!(decls.contains("faro_dup_FaroT_Outer"));
        assert!(decls.contains("faro_drop_FaroT_Outer"));
    }

    #[test]
    fn allows_heap_indirection_and_rejects_direct_by_value_cycle() {
        let mut ok_prog = MirProgram::new();
        ok_prog.structs.insert(
            "Tree".into(),
            mk_struct(
                "Tree",
                false,
                vec![
                    (
                        "children",
                        Ty::Named {
                            name: "Vec".into(),
                            args: vec![Ty::Named {
                                name: "Tree".into(),
                                args: vec![],
                            }],
                        },
                    ),
                    (
                        "parent",
                        Ty::Named {
                            name: "Handle".into(),
                            args: vec![Ty::Named {
                                name: "Tree".into(),
                                args: vec![],
                            }],
                        },
                    ),
                ],
            ),
        );
        assert!(CTypeRegistry::from_program(&ok_prog).is_ok());

        let mut bad_prog = MirProgram::new();
        bad_prog.structs.insert(
            "A".into(),
            mk_struct(
                "A",
                false,
                vec![(
                    "b",
                    Ty::Named {
                        name: "B".into(),
                        args: vec![],
                    },
                )],
            ),
        );
        bad_prog.structs.insert(
            "B".into(),
            mk_struct(
                "B",
                false,
                vec![(
                    "a",
                    Ty::Named {
                        name: "A".into(),
                        args: vec![],
                    },
                )],
            ),
        );
        let err = CTypeRegistry::from_program(&bad_prog).unwrap_err();
        assert!(err.contains("cycle"), "expected cycle error, got: {err}");
    }

    #[test]
    fn handles_arrays_refs_error_unions_empty_structs_and_fn_types() {
        use faro_syntax::ast::ParamMode;
        use faro_types::ty::RetTy;

        let mut prog = MirProgram::new();
        prog.structs
            .insert("EmptyC".into(), mk_struct("EmptyC", true, vec![]));
        prog.enums.insert("ErrA".into(), vec!["Fail".into()]);
        prog.enums.insert("ErrB".into(), vec!["Boom".into()]);
        prog.enum_payloads.insert(
            "ErrB".into(),
            BTreeMap::from([("Boom".into(), vec![Ty::Prim(PrimTy::String)])]),
        );

        let mut reg = CTypeRegistry::from_program(&prog).expect("valid");
        let empty_arr = Ty::Array(Box::new(Ty::Prim(PrimTy::String)), 0);
        let str_arr = Ty::Array(Box::new(Ty::Prim(PrimTy::String)), 3);
        let u64_arr = Ty::Array(Box::new(Ty::Prim(PrimTy::U64)), 4);
        let ref_u64 = Ty::Named {
            name: "Ref".into(),
            args: vec![Ty::Prim(PrimTy::U64)],
        };
        let mutref_u64 = Ty::Named {
            name: "MutRef".into(),
            args: vec![Ty::Prim(PrimTy::U64)],
        };
        let fn_ty = Ty::Fn {
            params: vec![(ParamMode::Borrow, Ty::Prim(PrimTy::I64))],
            ret: Box::new(RetTy::pure(Ty::Prim(PrimTy::I64))),
            uses: vec![],
        };
        let mut errs = BTreeSet::new();
        errs.insert("ErrA".into());
        errs.insert("ErrB".into());
        let eu_ty = Ty::ErrorUnion(errs);

        assert_eq!(reg.rc_kind(&u64_arr), RcKind::Copy);
        assert_eq!(reg.rc_kind(&str_arr), RcKind::Composite);
        assert_eq!(reg.rc_kind(&empty_arr), RcKind::Composite);
        assert_eq!(reg.rc_kind(&ref_u64), RcKind::Copy);
        assert_eq!(reg.rc_kind(&mutref_u64), RcKind::Copy);
        assert_eq!(reg.rc_kind(&fn_ty), RcKind::Composite);
        assert_eq!(reg.rc_kind(&eu_ty), RcKind::Composite);

        let nested_ref_i64 = Ty::Named {
            name: "Ref".into(),
            args: vec![Ty::Named {
                name: "Ref".into(),
                args: vec![Ty::Prim(PrimTy::I64)],
            }],
        };

        assert_eq!(reg.c_type(&ref_u64), "uint64_t const *");
        assert_eq!(reg.c_type(&nested_ref_i64), "int64_t const * const *");
        assert_eq!(reg.c_type(&mutref_u64), "uint64_t *");
        assert_eq!(reg.c_type(&fn_ty), "FaroClosure");
        let _ = reg.c_type(&empty_arr);
        let _ = reg.c_type(&str_arr);
        let _ = reg.c_type(&u64_arr);
        let _ = reg.c_type(&eu_ty);

        assert!(reg.c_type_of(&Ty::Prim(PrimTy::I64)).is_some());
        assert!(reg.c_type_of(&eu_ty).is_some());

        let decls = reg.emit_decls();
        assert!(decls.contains("typedef struct EmptyC {\n    uint8_t _empty;\n} EmptyC;"));
        assert!(decls.contains("FaroStr data[3];"));
        assert!(decls.contains("uint64_t data[4];"));
        assert!(decls.contains("(void)v;"));
        assert!(decls.contains("FaroClosure"));
        assert!(decls.contains("faro_dup_FaroClosure"));
    }

    #[test]
    fn registers_composite_types_from_subsequent_fn_types() {
        use faro_diag::Span;
        use faro_mir::MirFn;
        use faro_syntax::ast::ParamMode;
        use faro_types::ty::RetTy;

        let sp = Span::new("fn_rec.faro", 0, 1);
        let mut prog = MirProgram::new();

        // First Ty::Fn introduces only primitives.
        let mut f1 = MirFn::new("f1", "fn_rec.faro", Ty::Prim(PrimTy::Unit), sp.clone());
        f1.alloc_local(
            Some("cb1".into()),
            Ty::Fn {
                params: vec![(ParamMode::Borrow, Ty::Prim(PrimTy::I64))],
                ret: Box::new(RetTy::pure(Ty::Prim(PrimTy::I64))),
                uses: vec![],
            },
            false,
            false,
        );
        prog.alloc_fn(f1);

        // Second Ty::Fn introduces Option<String> and (i64, String) that appear nowhere else.
        let opt_str = Ty::Named {
            name: "Option".into(),
            args: vec![Ty::Prim(PrimTy::String)],
        };
        let tup_ty = Ty::Tuple(vec![Ty::Prim(PrimTy::I64), Ty::Prim(PrimTy::String)]);
        let mut f2 = MirFn::new("f2", "fn_rec.faro", Ty::Prim(PrimTy::Unit), sp);
        f2.alloc_local(
            Some("cb2".into()),
            Ty::Fn {
                params: vec![(ParamMode::Borrow, opt_str.clone())],
                ret: Box::new(RetTy::pure(tup_ty.clone())),
                uses: vec![],
            },
            false,
            false,
        );
        prog.alloc_fn(f2);

        let reg = CTypeRegistry::from_program(&prog).expect("valid");
        let decls = reg.emit_decls();
        assert!(
            decls.contains(&reg.c_type_of(&opt_str).expect("Option<String> registered")),
            "Option<String> missing from decls:\n{decls}"
        );
        assert!(
            decls.contains(&reg.c_type_of(&tup_ty).expect("Tuple registered")),
            "Tuple missing from decls:\n{decls}"
        );
    }

    #[test]
    fn unit_enum_uses_v_separator_and_rejects_type_and_field_collisions() {
        let mut prog = MirProgram::new();
        prog.enums
            .insert("Color".into(), vec!["Red".into(), "Blue".into()]);
        let reg = CTypeRegistry::from_program(&prog).expect("valid");
        let decls = reg.emit_decls();
        assert!(decls.contains("FaroT_Color_V_Red = 0"));
        assert!(decls.contains("FaroT_Color_V_Blue = 1"));

        // 1. @repr(C) colliding with runtime type name.
        let mut rt_clash = MirProgram::new();
        rt_clash
            .structs
            .insert("FaroStr".into(), mk_struct("FaroStr", true, vec![]));
        let err = CTypeRegistry::from_program(&rt_clash).unwrap_err();
        assert!(err.contains("reserved"), "unexpected err: {err}");

        // 2. @repr(C) colliding with FaroT_* generated type name.
        let mut type_clash = MirProgram::new();
        type_clash
            .structs
            .insert("Foo".into(), mk_struct("Foo", false, vec![]));
        type_clash
            .structs
            .insert("FaroT_Foo".into(), mk_struct("FaroT_Foo", true, vec![]));
        let err = CTypeRegistry::from_program(&type_clash).unwrap_err();
        assert!(
            err.contains("collides") || err.contains("collision"),
            "unexpected err: {err}"
        );

        // 3. Two fields in the same struct resolving to the same C field name.
        let mut field_clash = MirProgram::new();
        field_clash.structs.insert(
            "BadFields".into(),
            mk_struct(
                "BadFields",
                false,
                vec![
                    ("int", Ty::Prim(PrimTy::I64)),
                    ("faro_kw_int", Ty::Prim(PrimTy::I64)),
                ],
            ),
        );
        let err = CTypeRegistry::from_program(&field_clash).unwrap_err();
        assert!(
            err.contains("field name collision"),
            "unexpected err: {err}"
        );

        // 4. TaggedEnum payload variant colliding with faro_unit_empty.
        let mut enum_clash = MirProgram::new();
        enum_clash.enums.insert(
            "BadEnum".into(),
            vec!["None".into(), "faro_unit_empty".into()],
        );
        enum_clash.enum_payloads.insert(
            "BadEnum".into(),
            BTreeMap::from([("faro_unit_empty".into(), vec![Ty::Prim(PrimTy::I64)])]),
        );
        let err = CTypeRegistry::from_program(&enum_clash).unwrap_err();
        assert!(
            err.contains("union member collision"),
            "unexpected err: {err}"
        );
    }
}

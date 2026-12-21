use crate::ty::{PrimTy, RetTy, Ty};
use faro_diag::{Diagnostic, Span};
use faro_syntax::ast::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};

const PHASE0A_PRELUDE: &str = include_str!("../../../spec/std/phase0a_prelude.faro");

pub const CLOSED_ATTRS: &[&str] = &[
    "packed",
    "align",
    "repr",
    "section",
    "export",
    "interrupt",
    "panic_handler",
    "verify",
    "test",
];

pub const GLOBAL_RESERVED_NAMES: &[&str] =
    &["Some", "None", "Ok", "Err", "assert", "size_of", "align_of"];
pub const CONTRACT_RESERVED_NAMES: &[&str] = &["old", "forall", "exists", "result", "err"];

#[derive(Debug, Clone)]
pub struct SymbolTable {
    pub structs: HashMap<String, StructInfo>,
    pub enums: HashMap<String, EnumInfo>,
    pub fns: HashMap<String, FnInfo>,
    pub private_fns: HashMap<(String, String), FnInfo>,
    pub methods: HashMap<(String, String), FnInfo>,
    pub trait_impl_methods: HashMap<(String, String, String), FnInfo>,
    pub caps: HashMap<String, CapInfo>,
    pub traits: HashMap<String, TraitInfo>,
    pub type_aliases: HashMap<String, TypeAliasInfo>,
    pub consts: HashMap<String, ConstInfo>,
    pub statics: HashMap<String, StaticInfo>,
    pub mod_fns: HashMap<(String, String), FnInfo>,
    pub impls: Vec<ImplInfo>,
}

#[derive(Debug, Clone)]
pub struct ImplInfo {
    pub module_id: String,
    pub target_or_trait: String,
    pub for_type: Option<String>,
    pub uses: Vec<String>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct StructInfo {
    pub name: String,
    pub module_id: String,
    pub is_pub: bool,
    pub modifier: StructMod,
    pub is_repr_c: bool,
    pub type_params: Vec<String>,
    pub fields: Vec<FieldInfo>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct FieldInfo {
    pub is_pub: bool,
    pub name: String,
    pub ty: Ty,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct EnumInfo {
    pub name: String,
    pub module_id: String,
    pub is_pub: bool,
    pub type_params: Vec<String>,
    pub variants: BTreeMap<String, Vec<Ty>>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ParamInfo {
    pub mode: ParamMode,
    pub name: Option<String>,
    pub ty: Ty,
    pub is_self: bool,
}

#[derive(Debug, Clone)]
pub struct FnInfo {
    pub name: String,
    pub module_id: String,
    pub is_pub: bool,
    pub is_test: bool,
    pub is_extern: bool,
    pub type_params: Vec<String>,
    pub cap_params: Vec<String>,
    pub params: Vec<ParamInfo>,
    pub ret: RetTy,
    pub uses: Vec<String>,
    pub has_uses_clause: bool,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct CapInfo {
    pub name: String,
    pub ops: HashMap<String, FnInfo>,
    pub alias_targets: Option<Vec<String>>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct TraitInfo {
    pub name: String,
    pub type_params: Vec<String>,
    pub methods: HashMap<String, FnInfo>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct TypeAliasInfo {
    pub name: String,
    pub type_params: Vec<String>,
    pub ty: Ty,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ConstInfo {
    pub name: String,
    pub ty: Ty,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct StaticInfo {
    pub name: String,
    pub is_mut: bool,
    pub ty: Ty,
    pub span: Span,
}

pub fn validate_attrs(attrs: &[Attr], diags: &mut Vec<Diagnostic>) {
    for attr in attrs {
        if !CLOSED_ATTRS.contains(&attr.name.as_str()) {
            diags.push(Diagnostic::error(
                "E_UNKNOWN_ATTR",
                attr.span.clone(),
                format!(
                    "Unknown attribute `@{}`; allowed attributes are: {}.",
                    attr.name,
                    CLOSED_ATTRS.join(", ")
                ),
            ));
        }
    }
}

pub fn check_reserved_shadow(
    name: &str,
    span: &Span,
    in_contract: bool,
    diags: &mut Vec<Diagnostic>,
) {
    let is_reserved = GLOBAL_RESERVED_NAMES.contains(&name)
        || (in_contract && CONTRACT_RESERVED_NAMES.contains(&name))
        || name == "Self";
    if is_reserved {
        diags.push(Diagnostic::error(
            "E_RESERVED_NAME_SHADOWED",
            span.clone(),
            format!("Predeclared name `{name}` cannot be shadowed."),
        ));
    }
}

fn has_repr_c(attrs: &[Attr]) -> bool {
    attrs.iter().any(|a| {
        a.name == "repr"
            && a.args
                .iter()
                .any(|arg| matches!(arg, AttrArg::Ident(s) if s == "C"))
    })
}

pub(crate) fn eval_const_usize(expr: &Expr) -> Option<usize> {
    match &expr.kind {
        ExprKind::Int(raw) => {
            let clean = raw.replace('_', "");
            if let Some(hex) = clean
                .strip_prefix("0x")
                .or_else(|| clean.strip_prefix("0X"))
            {
                usize::from_str_radix(hex, 16).ok()
            } else if let Some(bin) = clean
                .strip_prefix("0b")
                .or_else(|| clean.strip_prefix("0B"))
            {
                usize::from_str_radix(bin, 2).ok()
            } else if let Some(oct) = clean
                .strip_prefix("0o")
                .or_else(|| clean.strip_prefix("0O"))
            {
                usize::from_str_radix(oct, 8).ok()
            } else {
                clean.parse::<usize>().ok()
            }
        }
        _ => None,
    }
}

impl SymbolTable {
    pub fn empty() -> Self {
        Self {
            structs: HashMap::new(),
            enums: HashMap::new(),
            fns: HashMap::new(),
            private_fns: HashMap::new(),
            methods: HashMap::new(),
            trait_impl_methods: HashMap::new(),
            caps: HashMap::new(),
            traits: HashMap::new(),
            type_aliases: HashMap::new(),
            consts: HashMap::new(),
            statics: HashMap::new(),
            mod_fns: HashMap::new(),
            impls: Vec::new(),
        }
    }

    pub fn with_prelude() -> Self {
        let mut table = Self::empty();
        let parsed = faro_syntax::parse_file("<prelude>", PHASE0A_PRELUDE);
        assert!(
            parsed.diagnostics.is_empty(),
            "built-in prelude failed to parse: {:?}",
            parsed.diagnostics
        );
        let mut prelude_diags = Vec::new();
        table.collect_file("<prelude>", &parsed.file, &mut prelude_diags);
        assert!(
            prelude_diags.is_empty(),
            "built-in prelude produced diagnostics: {:?}",
            prelude_diags
        );
        table.register_builtin_primitives();
        table
    }

    fn register_builtin_primitives(&mut self) {
        let sp = Span::new("<prelude>", 0, 0);
        let all_ints = [
            PrimTy::U8,
            PrimTy::U16,
            PrimTy::U32,
            PrimTy::U64,
            PrimTy::Usize,
            PrimTy::I8,
            PrimTy::I16,
            PrimTy::I32,
            PrimTy::I64,
            PrimTy::Isize,
        ];
        let to_string_targets = [
            PrimTy::U8,
            PrimTy::U16,
            PrimTy::U32,
            PrimTy::U64,
            PrimTy::Usize,
            PrimTy::I8,
            PrimTy::I16,
            PrimTy::I32,
            PrimTy::I64,
            PrimTy::Isize,
            PrimTy::F32,
            PrimTy::F64,
            PrimTy::Bool,
            PrimTy::Char,
        ];

        for prim in to_string_targets {
            self.methods.insert(
                (prim.name().to_string(), "to_string".to_string()),
                FnInfo {
                    name: "to_string".into(),
                    module_id: "<prelude>".into(),
                    is_pub: true,
                    is_test: false,
                    is_extern: false,
                    type_params: vec![],
                    cap_params: vec![],
                    params: vec![ParamInfo {
                        mode: ParamMode::Borrow,
                        name: Some("self".into()),
                        ty: Ty::Prim(prim),
                        is_self: true,
                    }],
                    ret: RetTy::pure(Ty::Prim(PrimTy::String)),
                    uses: vec!["Alloc".into()],
                    has_uses_clause: true,
                    span: sp.clone(),
                },
            );
        }

        // Explicit numeric conversions: `u64.from_u32(x)`, etc. + wrapping/checked/saturating ops
        for target in all_ints {
            for src in all_ints {
                let mname = format!("from_{}", src.name());
                self.methods.insert(
                    (target.name().to_string(), mname.clone()),
                    FnInfo {
                        name: mname,
                        module_id: "<prelude>".into(),
                        is_pub: true,
                        is_test: false,
                        is_extern: false,
                        type_params: vec![],
                        cap_params: vec![],
                        params: vec![ParamInfo {
                            mode: ParamMode::Borrow,
                            name: Some("value".into()),
                            ty: Ty::Prim(src),
                            is_self: false,
                        }],
                        ret: RetTy::pure(Ty::Prim(target)),
                        uses: vec![],
                        has_uses_clause: false,
                        span: sp.clone(),
                    },
                );
            }
            for op in [
                "wrapping_add",
                "wrapping_sub",
                "wrapping_mul",
                "saturating_add",
                "saturating_sub",
                "saturating_mul",
            ] {
                self.methods.insert(
                    (target.name().to_string(), op.to_string()),
                    FnInfo {
                        name: op.into(),
                        module_id: "<prelude>".into(),
                        is_pub: true,
                        is_test: false,
                        is_extern: false,
                        type_params: vec![],
                        cap_params: vec![],
                        params: vec![
                            ParamInfo {
                                mode: ParamMode::Borrow,
                                name: Some("self".into()),
                                ty: Ty::Prim(target),
                                is_self: true,
                            },
                            ParamInfo {
                                mode: ParamMode::Borrow,
                                name: Some("rhs".into()),
                                ty: Ty::Prim(target),
                                is_self: false,
                            },
                        ],
                        ret: RetTy::pure(Ty::Prim(target)),
                        uses: vec![],
                        has_uses_clause: false,
                        span: sp.clone(),
                    },
                );
            }
            for op in ["checked_add", "checked_sub", "checked_mul"] {
                self.methods.insert(
                    (target.name().to_string(), op.to_string()),
                    FnInfo {
                        name: op.into(),
                        module_id: "<prelude>".into(),
                        is_pub: true,
                        is_test: false,
                        is_extern: false,
                        type_params: vec![],
                        cap_params: vec![],
                        params: vec![
                            ParamInfo {
                                mode: ParamMode::Borrow,
                                name: Some("self".into()),
                                ty: Ty::Prim(target),
                                is_self: true,
                            },
                            ParamInfo {
                                mode: ParamMode::Borrow,
                                name: Some("rhs".into()),
                                ty: Ty::Prim(target),
                                is_self: false,
                            },
                        ],
                        ret: RetTy::pure(Ty::Named {
                            name: "Option".into(),
                            args: vec![Ty::Prim(target)],
                        }),
                        uses: vec![],
                        has_uses_clause: false,
                        span: sp.clone(),
                    },
                );
            }
        }

        // Standard environment caps not yet in phase0a_prelude.faro
        for extra_cap in ["Fs", "Net"] {
            self.caps
                .entry(extra_cap.into())
                .or_insert_with(|| CapInfo {
                    name: extra_cap.into(),
                    ops: HashMap::new(),
                    alias_targets: None,
                    span: sp.clone(),
                });
        }

        // Builtin PanicInfo struct for @panic_handler
        self.structs
            .entry("PanicInfo".into())
            .or_insert_with(|| StructInfo {
                name: "PanicInfo".into(),
                module_id: "<prelude>".into(),
                is_pub: true,
                modifier: StructMod::View,
                is_repr_c: false,
                type_params: vec![],
                fields: vec![FieldInfo {
                    is_pub: true,
                    name: "message".into(),
                    ty: Ty::Prim(PrimTy::Str),
                    span: sp.clone(),
                }],
                span: sp.clone(),
            });

        // Builtin prelude assert(cond: bool)
        self.fns.insert(
            "assert".into(),
            FnInfo {
                name: "assert".into(),
                module_id: "<prelude>".into(),
                is_pub: true,
                is_test: false,
                is_extern: false,
                type_params: vec![],
                cap_params: vec![],
                params: vec![ParamInfo {
                    mode: ParamMode::Borrow,
                    name: Some("cond".into()),
                    ty: Ty::Prim(PrimTy::Bool),
                    is_self: false,
                }],
                ret: RetTy::unit(),
                uses: vec![],
                has_uses_clause: false,
                span: sp,
            },
        );
    }

    /// Two-pass declaration collection per file so forward references between structs/enums/fns resolve cleanly.
    pub fn collect_file(&mut self, module_id: &str, file: &File, diags: &mut Vec<Diagnostic>) {
        self.collect_file_pass1(module_id, file, diags);
        self.collect_file_pass2(module_id, file, diags);
    }

    /// Pass 1: register nominal type names (structs, enums, caps, traits, type-alias shells).
    pub fn collect_file_pass1(
        &mut self,
        module_id: &str,
        file: &File,
        diags: &mut Vec<Diagnostic>,
    ) {
        for item in &file.items {
            validate_attrs(&item.attrs, diags);
            match &item.kind {
                ItemKind::Struct(s) => {
                    if !is_prelude(module_id) {
                        check_reserved_shadow(&s.name, &s.span, false, diags);
                        check_generics_reserved(&s.generics, diags);
                        if self
                            .structs
                            .get(&s.name)
                            .is_some_and(|prev| !is_prelude(&prev.module_id))
                        {
                            diags.push(Diagnostic::error(
                                "E_DUPLICATE_DEF",
                                s.span.clone(),
                                format!("Duplicate struct definition `{}`.", s.name),
                            ));
                        }
                    }
                    let type_params = extract_type_params(&s.generics);
                    self.structs.insert(
                        s.name.clone(),
                        StructInfo {
                            name: s.name.clone(),
                            module_id: module_id.to_string(),
                            is_pub: item.is_pub,
                            modifier: s.modifier,
                            is_repr_c: has_repr_c(&item.attrs),
                            type_params,
                            fields: vec![],
                            span: s.span.clone(),
                        },
                    );
                }
                ItemKind::Enum(e) => {
                    if !is_prelude(module_id) {
                        check_reserved_shadow(&e.name, &e.span, false, diags);
                        check_generics_reserved(&e.generics, diags);
                        if self
                            .enums
                            .get(&e.name)
                            .is_some_and(|prev| !is_prelude(&prev.module_id))
                        {
                            diags.push(Diagnostic::error(
                                "E_DUPLICATE_DEF",
                                e.span.clone(),
                                format!("Duplicate enum definition `{}`.", e.name),
                            ));
                        }
                    }
                    self.enums.insert(
                        e.name.clone(),
                        EnumInfo {
                            name: e.name.clone(),
                            module_id: module_id.to_string(),
                            is_pub: item.is_pub,
                            type_params: extract_type_params(&e.generics),
                            variants: BTreeMap::new(),
                            span: e.span.clone(),
                        },
                    );
                }
                ItemKind::Cap(c) => {
                    if !is_prelude(module_id) {
                        check_reserved_shadow(&c.name, &c.span, false, diags);
                    }
                    self.caps.insert(
                        c.name.clone(),
                        CapInfo {
                            name: c.name.clone(),
                            ops: HashMap::new(),
                            alias_targets: match &c.body {
                                CapBody::Alias(paths) => {
                                    Some(paths.iter().map(|p| p.segments.join(".")).collect())
                                }
                                CapBody::Ops(_) => None,
                            },
                            span: c.span.clone(),
                        },
                    );
                }
                ItemKind::Trait(t) => {
                    if !is_prelude(module_id) {
                        check_reserved_shadow(&t.name, &t.span, false, diags);
                        check_generics_reserved(&t.generics, diags);
                    }
                    self.traits.insert(
                        t.name.clone(),
                        TraitInfo {
                            name: t.name.clone(),
                            type_params: extract_type_params(&t.generics),
                            methods: HashMap::new(),
                            span: t.span.clone(),
                        },
                    );
                }
                ItemKind::TypeAlias(ta) => {
                    if !is_prelude(module_id) {
                        check_reserved_shadow(&ta.name, &ta.span, false, diags);
                        check_generics_reserved(&ta.generics, diags);
                    }
                    let tps = extract_type_params(&ta.generics);
                    self.type_aliases.insert(
                        ta.name.clone(),
                        TypeAliasInfo {
                            name: ta.name.clone(),
                            type_params: tps,
                            ty: Ty::Error,
                            span: ta.span.clone(),
                        },
                    );
                }
                _ => {}
            }
        }
    }

    /// Pass 2: resolve type aliases, fields, variants, fns, caps, traits, impls, consts, statics, externs, and inline mods.
    pub fn collect_file_pass2(
        &mut self,
        module_id: &str,
        file: &File,
        diags: &mut Vec<Diagnostic>,
    ) {
        // Pass 2a: resolve type alias targets now that all nominal types are registered
        for item in &file.items {
            if let ItemKind::TypeAlias(ta) = &item.kind {
                let tps = extract_type_params(&ta.generics);
                let resolved = self.resolve_type_expr(&ta.ty, &tps, diags);
                if let Some(info) = self.type_aliases.get_mut(&ta.name) {
                    info.ty = resolved;
                }
            }
        }

        // Pass 2b: populate fields, variants, signatures, impls, consts, statics, externs, inline mods
        for item in &file.items {
            match &item.kind {
                ItemKind::Struct(s) => {
                    let tps = extract_type_params(&s.generics);
                    let mut fields = Vec::new();
                    for member in &s.members {
                        if let StructMember::Field(f) = member {
                            let ty = self.resolve_type_expr(&f.ty, &tps, diags);
                            fields.push(FieldInfo {
                                is_pub: f.is_pub,
                                name: f.name.clone(),
                                ty,
                                span: f.span.clone(),
                            });
                        }
                    }
                    if let Some(info) = self.structs.get_mut(&s.name) {
                        info.fields = fields;
                    }
                }
                ItemKind::Enum(e) => {
                    let tps = extract_type_params(&e.generics);
                    let mut variants = BTreeMap::new();
                    for v in &e.variants {
                        let payload = v
                            .payload
                            .iter()
                            .map(|t| self.resolve_type_expr(t, &tps, diags))
                            .collect();
                        variants.insert(v.name.clone(), payload);
                    }
                    if let Some(info) = self.enums.get_mut(&e.name) {
                        info.variants = variants;
                    }
                }
                ItemKind::Fn(f) => {
                    let is_test = item.attrs.iter().any(|a| a.name == "test");
                    if !is_prelude(module_id) {
                        check_reserved_shadow(&f.sig.name, &f.sig.span, false, diags);
                        if !item.is_pub && f.sig.has_uses_clause {
                            diags.push(Diagnostic::error(
                                "E_PRIVATE_FN_USES",
                                f.sig.span.clone(),
                                format!(
                                    "Private function `{}` must omit `uses [...]`; capabilities are inferred per module.",
                                    f.sig.name
                                ),
                            ));
                        }
                    }
                    let info = self.build_fn_info(
                        module_id,
                        item.is_pub,
                        is_test,
                        false,
                        &f.sig,
                        None,
                        &[],
                        diags,
                    );
                    if item.is_pub || is_prelude(module_id) {
                        if !is_prelude(module_id)
                            && (self.fns.contains_key(&info.name)
                                || self
                                    .private_fns
                                    .contains_key(&(module_id.to_string(), info.name.clone())))
                        {
                            diags.push(Diagnostic::error(
                                "E_DUPLICATE_DEF",
                                info.span.clone(),
                                format!("Duplicate function definition `{}`.", info.name),
                            ));
                        }
                        self.fns.insert(info.name.clone(), info);
                    } else {
                        let key = (module_id.to_string(), info.name.clone());
                        if self.private_fns.contains_key(&key)
                            || self
                                .fns
                                .get(&info.name)
                                .is_some_and(|existing| existing.module_id == module_id)
                        {
                            diags.push(Diagnostic::error(
                                "E_DUPLICATE_DEF",
                                info.span.clone(),
                                format!("Duplicate function definition `{}`.", info.name),
                            ));
                        }
                        self.private_fns.insert(key, info);
                    }
                }
                ItemKind::Cap(c) => {
                    if let CapBody::Ops(sigs) = &c.body {
                        let mut ops = HashMap::new();
                        for sig in sigs {
                            let mut op_info = self.build_fn_info(
                                module_id,
                                true,
                                false,
                                false,
                                sig,
                                Some(Ty::Named {
                                    name: c.name.clone(),
                                    args: vec![],
                                }),
                                &[],
                                diags,
                            );
                            if !op_info.uses.contains(&c.name) {
                                op_info.uses.push(c.name.clone());
                            }
                            ops.insert(op_info.name.clone(), op_info);
                        }
                        if let Some(cap) = self.caps.get_mut(&c.name) {
                            cap.ops = ops;
                        }
                    }
                }
                ItemKind::Trait(t) => {
                    let tps = extract_type_params(&t.generics);
                    let mut methods = HashMap::new();
                    for sig in &t.methods {
                        let minfo = self.build_fn_info(
                            module_id,
                            true,
                            false,
                            false,
                            sig,
                            Some(Ty::TypeParam("Self".into())),
                            &tps,
                            diags,
                        );
                        methods.insert(minfo.name.clone(), minfo);
                    }
                    if let Some(tr) = self.traits.get_mut(&t.name) {
                        tr.methods = methods;
                    }
                }
                ItemKind::Impl(imp) => {
                    if !is_prelude(module_id) {
                        check_generics_reserved(&imp.generics, diags);
                    }
                    let impl_tps = extract_type_params(&imp.generics);
                    let self_ty_ast = imp.for_type.as_ref().unwrap_or(&imp.target_or_trait);
                    let self_ty = self.resolve_type_expr(self_ty_ast, &impl_tps, diags);
                    let target_ty = if imp.for_type.is_some() {
                        self.resolve_type_expr(&imp.target_or_trait, &impl_tps, diags)
                    } else {
                        self_ty.clone()
                    };
                    let target_or_trait =
                        type_head_name(&target_ty).unwrap_or_else(|| target_ty.display());
                    let for_type = imp
                        .for_type
                        .as_ref()
                        .map(|_| type_head_name(&self_ty).unwrap_or_else(|| self_ty.display()));
                    let impl_uses = imp.uses.iter().map(|p| p.segments.join(".")).collect();
                    let trait_name = if imp.for_type.is_some() {
                        Some(target_or_trait.clone())
                    } else {
                        None
                    };
                    self.impls.push(ImplInfo {
                        module_id: module_id.to_string(),
                        target_or_trait,
                        for_type,
                        uses: impl_uses,
                        span: imp.span.clone(),
                    });
                    let recv_name = type_head_name(&self_ty);
                    for m in &imp.methods {
                        validate_attrs(&m.attrs, diags);
                        if imp.for_type.is_none()
                            && !m.is_pub
                            && m.func.sig.has_uses_clause
                            && !is_prelude(module_id)
                        {
                            diags.push(Diagnostic::error(
                                "E_PRIVATE_FN_USES",
                                m.func.sig.span.clone(),
                                format!(
                                    "Private function `{}` must omit `uses [...]`; capabilities are inferred per module.",
                                    m.func.sig.name
                                ),
                            ));
                        }
                        let minfo = self.build_fn_info(
                            module_id,
                            m.is_pub,
                            false,
                            false,
                            &m.func.sig,
                            Some(self_ty.clone()),
                            &impl_tps,
                            diags,
                        );
                        if let Some(ref rname) = recv_name {
                            if let Some(ref tname) = trait_name {
                                self.trait_impl_methods.insert(
                                    (tname.clone(), rname.clone(), minfo.name.clone()),
                                    minfo.clone(),
                                );
                            }
                            self.methods
                                .insert((rname.clone(), minfo.name.clone()), minfo);
                        }
                    }
                }
                ItemKind::Const(c) => {
                    if !is_prelude(module_id) {
                        check_reserved_shadow(&c.name, &c.span, false, diags);
                    }
                    let ty = self.resolve_type_expr(&c.ty, &[], diags);
                    self.consts.insert(
                        c.name.clone(),
                        ConstInfo {
                            name: c.name.clone(),
                            ty,
                            span: c.span.clone(),
                        },
                    );
                }
                ItemKind::Static(s) => {
                    if !is_prelude(module_id) {
                        check_reserved_shadow(&s.name, &s.span, false, diags);
                    }
                    let ty = self.resolve_type_expr(&s.ty, &[], diags);
                    self.statics.insert(
                        s.name.clone(),
                        StaticInfo {
                            name: s.name.clone(),
                            is_mut: s.is_mut,
                            ty,
                            span: s.span.clone(),
                        },
                    );
                }
                ItemKind::Extern(ext) => {
                    for sig in &ext.sigs {
                        let finfo = self.build_fn_info(
                            module_id,
                            false,
                            false,
                            true,
                            sig,
                            None,
                            &[],
                            diags,
                        );
                        self.fns.insert(finfo.name.clone(), finfo);
                    }
                }
                ItemKind::Mod(m) => {
                    if let Some(items) = &m.items {
                        let mod_id = format!("{module_id}::{}", m.name);
                        for sub in items {
                            validate_attrs(&sub.attrs, diags);
                            if let ItemKind::Fn(f) = &sub.kind {
                                if !is_prelude(&mod_id) {
                                    check_reserved_shadow(&f.sig.name, &f.sig.span, false, diags);
                                    if !sub.is_pub && f.sig.has_uses_clause {
                                        diags.push(Diagnostic::error(
                                            "E_PRIVATE_FN_USES",
                                            f.sig.span.clone(),
                                            format!(
                                                "Private function `{}` must omit `uses [...]`; capabilities are inferred per module.",
                                                f.sig.name
                                            ),
                                        ));
                                    }
                                }
                                let finfo = self.build_fn_info(
                                    &mod_id,
                                    sub.is_pub,
                                    false,
                                    false,
                                    &f.sig,
                                    None,
                                    &[],
                                    diags,
                                );
                                self.mod_fns
                                    .insert((m.name.clone(), finfo.name.clone()), finfo);
                            }
                        }
                    }
                }
                ItemKind::TypeAlias(_) | ItemKind::Use(_) | ItemKind::Comptime(_) => {}
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn build_fn_info(
        &self,
        module_id: &str,
        is_pub: bool,
        is_test: bool,
        is_extern: bool,
        sig: &FnSig,
        self_ty: Option<Ty>,
        outer_tps: &[String],
        diags: &mut Vec<Diagnostic>,
    ) -> FnInfo {
        let mut type_params: Vec<String> = outer_tps.to_vec();
        let mut cap_params = Vec::new();
        for gp in &sig.generics {
            match gp {
                GenericParam::Type { name, span, .. } => {
                    if !is_prelude(module_id) {
                        check_reserved_shadow(name, span, false, diags);
                    }
                    type_params.push(name.clone());
                }
                GenericParam::Cap { name, span } => {
                    if !is_prelude(module_id) {
                        check_reserved_shadow(name, span, false, diags);
                    }
                    cap_params.push(name.clone());
                }
            }
        }

        let mut params = Vec::new();
        for p in &sig.params {
            match p {
                Param::SelfParam { mode, .. } => {
                    params.push(ParamInfo {
                        mode: *mode,
                        name: Some("self".into()),
                        ty: self_ty.clone().unwrap_or(Ty::Error),
                        is_self: true,
                    });
                }
                Param::Named {
                    mode,
                    name,
                    ty,
                    span,
                } => {
                    if !is_prelude(module_id) {
                        check_reserved_shadow(name, span, false, diags);
                    }
                    let resolved = self.resolve_type_expr(ty, &type_params, diags);
                    params.push(ParamInfo {
                        mode: *mode,
                        name: Some(name.clone()),
                        ty: resolved,
                        is_self: false,
                    });
                }
            }
        }

        let ret = self.resolve_ret_type(&sig.ret, &type_params, diags);
        let uses = sig.uses.iter().map(|p| p.segments.join(".")).collect();

        FnInfo {
            name: sig.name.clone(),
            module_id: module_id.to_string(),
            is_pub,
            is_test,
            is_extern,
            type_params,
            cap_params,
            params,
            ret,
            uses,
            has_uses_clause: sig.has_uses_clause,
            span: sig.span.clone(),
        }
    }

    pub fn resolve_ret_type(
        &self,
        ret: &Option<RetType>,
        type_params: &[String],
        diags: &mut Vec<Diagnostic>,
    ) -> RetTy {
        let Some(ret) = ret else {
            return RetTy::unit();
        };
        let ty = self.resolve_type_expr(&ret.ty, type_params, diags);
        let mut errors = BTreeSet::new();
        for ep in &ret.errors {
            let name = ep.segments.join(".");
            if !self.enums.contains_key(&name) {
                diags.push(Diagnostic::error(
                    "E_ERROR_NOT_ENUM",
                    ep.span.clone(),
                    format!("Error set member `{name}` must be an `enum`."),
                ));
            }
            errors.insert(name);
        }
        RetTy { ty, errors }
    }

    pub fn resolve_type_expr(
        &self,
        ty: &TypeExpr,
        type_params: &[String],
        diags: &mut Vec<Diagnostic>,
    ) -> Ty {
        match ty {
            TypeExpr::Error(_) => Ty::Error,
            TypeExpr::Static { inner, .. } => {
                let inner_ty = self.resolve_type_expr(inner, type_params, diags);
                match inner_ty {
                    Ty::Prim(PrimTy::Str) => Ty::Prim(PrimTy::StaticStr),
                    Ty::Named { name, args } if name == "Slice" => Ty::Named {
                        name: "StaticSlice".into(),
                        args,
                    },
                    other => other,
                }
            }
            TypeExpr::Tuple { elems, .. } => match elems.len() {
                0 => Ty::Prim(PrimTy::Unit),
                1 => self.resolve_type_expr(&elems[0], type_params, diags),
                _ => Ty::Tuple(
                    elems
                        .iter()
                        .map(|e| self.resolve_type_expr(e, type_params, diags))
                        .collect(),
                ),
            },
            TypeExpr::Array { elem, len, .. } => {
                let elem_ty = self.resolve_type_expr(elem, type_params, diags);
                let n = eval_const_usize(len).unwrap_or(0);
                Ty::Array(Box::new(elem_ty), n)
            }
            TypeExpr::Fn {
                params, ret, uses, ..
            } => {
                let ps = params
                    .iter()
                    .map(|p| (p.mode, self.resolve_type_expr(&p.ty, type_params, diags)))
                    .collect();
                let r = match ret {
                    Some(rt) => self.resolve_ret_type(&Some((**rt).clone()), type_params, diags),
                    None => RetTy::unit(),
                };
                Ty::Fn {
                    params: ps,
                    ret: Box::new(r),
                    uses: uses.iter().map(|u| u.segments.join(".")).collect(),
                }
            }
            TypeExpr::Named { path, args, span } => {
                let name = path.segments.join(".");
                if name == "<error>" {
                    return Ty::Error;
                }
                if type_params.contains(&name) || name == "Self" {
                    return Ty::TypeParam(name);
                }
                if let Some(p) = PrimTy::from_name(&name) {
                    return Ty::Prim(p);
                }
                let resolved_args: Vec<Ty> = args
                    .iter()
                    .map(|a| self.resolve_type_expr(a, type_params, diags))
                    .collect();
                if let Some(alias) = self.type_aliases.get(&name) {
                    let mut map = HashMap::new();
                    for (tp, arg) in alias.type_params.iter().zip(resolved_args.iter()) {
                        map.insert(tp.clone(), arg.clone());
                    }
                    return alias.ty.subst(&map);
                }
                if !self.structs.contains_key(&name)
                    && !self.enums.contains_key(&name)
                    && !self.traits.contains_key(&name)
                    && !self.caps.contains_key(&name)
                {
                    diags.push(Diagnostic::error(
                        "E_UNKNOWN_TYPE",
                        span.clone(),
                        format!("Unknown type `{name}`."),
                    ));
                    return Ty::Error;
                }
                Ty::Named {
                    name,
                    args: resolved_args,
                }
            }
        }
    }

    pub fn lookup_fn(&self, current_module: &str, name: &str) -> Option<&FnInfo> {
        self.private_fns
            .get(&(current_module.to_string(), name.to_string()))
            .or_else(|| self.fns.get(name))
    }

    pub fn lookup_method(&self, receiver_type_name: &str, method: &str) -> Option<&FnInfo> {
        self.methods
            .get(&(receiver_type_name.to_string(), method.to_string()))
    }

    pub fn lookup_impl_method(
        &self,
        trait_or_cap: Option<&str>,
        receiver_type_name: &str,
        method: &str,
    ) -> Option<&FnInfo> {
        if let Some(tr) = trait_or_cap {
            if let Some(info) = self.trait_impl_methods.get(&(
                tr.to_string(),
                receiver_type_name.to_string(),
                method.to_string(),
            )) {
                return Some(info);
            }
        }
        self.lookup_method(receiver_type_name, method)
    }

    pub fn lookup_cap_op(&self, cap_name: &str, op: &str) -> Option<&FnInfo> {
        self.caps.get(cap_name).and_then(|c| c.ops.get(op))
    }

    pub fn expand_cap_alias(&self, cap_name: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut visited = BTreeSet::new();
        self.expand_cap_rec(cap_name, &mut visited, &mut out);
        out
    }

    fn expand_cap_rec(&self, name: &str, visited: &mut BTreeSet<String>, out: &mut Vec<String>) {
        if !visited.insert(name.to_string()) {
            return;
        }
        if let Some(cap) = self.caps.get(name) {
            if let Some(targets) = &cap.alias_targets {
                for t in targets {
                    self.expand_cap_rec(t, visited, out);
                }
                return;
            }
        }
        out.push(name.to_string());
    }
}

fn is_prelude(module_id: &str) -> bool {
    module_id == "<prelude>" || module_id.starts_with("<prelude>::")
}

fn check_generics_reserved(generics: &[GenericParam], diags: &mut Vec<Diagnostic>) {
    for gp in generics {
        match gp {
            GenericParam::Type { name, span, .. } | GenericParam::Cap { name, span } => {
                check_reserved_shadow(name, span, false, diags);
            }
        }
    }
}

fn extract_type_params(generics: &[GenericParam]) -> Vec<String> {
    generics
        .iter()
        .filter_map(|g| match g {
            GenericParam::Type { name, .. } => Some(name.clone()),
            GenericParam::Cap { .. } => None,
        })
        .collect()
}

pub fn type_head_name(ty: &Ty) -> Option<String> {
    match ty {
        Ty::Prim(p) => Some(p.name().to_string()),
        Ty::Named { name, .. } => Some(name.clone()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use faro_syntax::parse_file;

    #[test]
    fn prelude_loads_builtins_and_ui_module() {
        let table = SymbolTable::with_prelude();
        assert!(table.structs.contains_key("Vec"));
        assert!(table.structs.contains_key("Store"));
        assert!(table.structs.contains_key("Mmio"));
        assert!(table.enums.contains_key("Option"));
        assert!(table.caps.contains_key("Clock"));
        assert!(table.caps.contains_key("Hardware"));
        assert!(table.caps.contains_key("Ui"));
        assert!(table.mod_fns.contains_key(&("ui".into(), "vstack".into())));
        assert!(table
            .methods
            .contains_key(&("Vec".into(), "with_capacity".into())));
        assert!(table
            .methods
            .contains_key(&("u64".into(), "from_u32".into())));
        assert!(table
            .methods
            .contains_key(&("i32".into(), "to_string".into())));
    }

    #[test]
    fn rejects_unknown_attribute_private_fn_uses_and_reserved_param_shadow() {
        let src = "@custom_attr\npub fn a(Some: u64) {}\nfn priv_bad() uses [Alloc] {}\n";
        let parsed = parse_file("t.faro", src);
        assert!(parsed.diagnostics.is_empty());
        let mut table = SymbolTable::with_prelude();
        let mut diags = Vec::new();
        table.collect_file("t.faro", &parsed.file, &mut diags);
        let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_UNKNOWN_ATTR"), "{codes:?}");
        assert!(codes.contains(&"E_RESERVED_NAME_SHADOWED"), "{codes:?}");
        assert!(codes.contains(&"E_PRIVATE_FN_USES"), "{codes:?}");
    }

    #[test]
    fn expands_capability_aliases() {
        let src = "pub cap Db {}\npub cap Backend = [Alloc, Async, Db]\n";
        let parsed = parse_file("c.faro", src);
        let mut table = SymbolTable::with_prelude();
        let mut diags = Vec::new();
        table.collect_file("c.faro", &parsed.file, &mut diags);
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(
            table.expand_cap_alias("Backend"),
            vec!["Alloc", "Async", "Db"]
        );
    }

    #[test]
    fn rejects_size_of_align_of_and_item_or_generic_reserved_shadowing() {
        let src = "\
pub fn size_of() {}
pub fn ok_name<align_of>() {}
pub struct Ok {}
pub const Err: u64 = 1
pub static assert: bool = true
pub type None = u64
mod m {
    pub fn Some() {}
}
";
        let parsed = parse_file("r.faro", src);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let mut table = SymbolTable::with_prelude();
        let mut diags = Vec::new();
        table.collect_file("r.faro", &parsed.file, &mut diags);
        let shadow_count = diags
            .iter()
            .filter(|d| d.code == "E_RESERVED_NAME_SHADOWED")
            .count();
        assert_eq!(shadow_count, 7, "{diags:?}");
    }

    #[test]
    fn resolves_forward_referencing_type_alias() {
        let src = "\
pub type MyAlias = LaterStruct
pub struct LaterStruct {
    pub x: u64,
}
pub fn takes_alias(v: MyAlias) -> MyAlias {
    return v
}
";
        let parsed = parse_file("alias.faro", src);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let mut table = SymbolTable::with_prelude();
        let mut diags = Vec::new();
        table.collect_file("alias.faro", &parsed.file, &mut diags);
        assert!(diags.is_empty(), "{diags:?}");
        let alias = table
            .type_aliases
            .get("MyAlias")
            .expect("MyAlias registered");
        assert_eq!(
            alias.ty,
            Ty::Named {
                name: "LaterStruct".into(),
                args: vec![],
            }
        );
    }

    #[test]
    fn checks_private_fn_uses_and_attrs_in_impl_and_mod_while_allowing_cap_impl() {
        let src = "\
pub cap Db {
    fn op(self) uses [Alloc]
}
pub struct PgPool {}
impl PgPool {
    @bogus_impl_attr
    fn bad_priv(self) uses [Alloc] {}
    pub fn good_pub(self) uses [Alloc] {}
}
impl Db for PgPool {
    fn op(self) uses [Alloc] {}
}
mod sub {
    @bogus_mod_attr
    fn bad_mod_priv() uses [Alloc] {}
    pub fn good_mod_pub() uses [Alloc] {}
}
";
        let parsed = parse_file("im.faro", src);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let mut table = SymbolTable::with_prelude();
        let mut diags = Vec::new();
        table.collect_file("im.faro", &parsed.file, &mut diags);
        let priv_uses: Vec<&Diagnostic> = diags
            .iter()
            .filter(|d| d.code == "E_PRIVATE_FN_USES")
            .collect();
        assert_eq!(priv_uses.len(), 2, "{diags:?}");
        let unknown_attrs: Vec<&Diagnostic> = diags
            .iter()
            .filter(|d| d.code == "E_UNKNOWN_ATTR")
            .collect();
        assert_eq!(unknown_attrs.len(), 2, "{diags:?}");
    }

    #[test]
    fn rejects_non_enum_error_set_and_duplicate_defs() {
        let src = "\
pub struct NotAnEnum {}
pub fn f() -> u64 ! NotAnEnum { return 0 }
pub struct DupS {}
pub struct DupS {}
pub enum DupE { A }
pub enum DupE { B }
pub fn dup_f() {}
pub fn dup_f() {}
";
        let parsed = parse_file("d.faro", src);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let mut table = SymbolTable::with_prelude();
        let mut diags = Vec::new();
        table.collect_file("d.faro", &parsed.file, &mut diags);
        let err_not_enum = diags
            .iter()
            .filter(|d| d.code == "E_ERROR_NOT_ENUM")
            .count();
        let dup_defs = diags.iter().filter(|d| d.code == "E_DUPLICATE_DEF").count();
        assert_eq!(err_not_enum, 1, "{diags:?}");
        assert_eq!(dup_defs, 3, "{diags:?}");
    }

    #[test]
    fn two_pass_cross_file_private_fns_and_impl_info() {
        let mod_a = "\
pub fn use_b(b: TargetB) -> u64 { return 1 }
fn helper() -> u64 { return 10 }
";
        let mod_b = "\
pub struct TargetB { pub x: u64 }
pub cap MyCap { fn ping(self) }
impl MyCap for TargetB uses [Alloc] {
    fn ping(self) {}
}
fn helper() -> u64 { return 20 }
";
        let pa = parse_file("a.faro", mod_a);
        let pb = parse_file("b.faro", mod_b);
        assert!(pa.diagnostics.is_empty(), "{:?}", pa.diagnostics);
        assert!(pb.diagnostics.is_empty(), "{:?}", pb.diagnostics);

        let mut table = SymbolTable::with_prelude();
        let mut diags = Vec::new();
        table.collect_file_pass1("a", &pa.file, &mut diags);
        table.collect_file_pass1("b", &pb.file, &mut diags);
        table.collect_file_pass2("a", &pa.file, &mut diags);
        table.collect_file_pass2("b", &pb.file, &mut diags);
        assert!(diags.is_empty(), "{diags:?}");

        assert_eq!(table.private_fns.len(), 2);
        assert_eq!(table.lookup_fn("a", "helper").unwrap().module_id, "a");
        assert_eq!(table.lookup_fn("b", "helper").unwrap().module_id, "b");

        let cap_impl = table
            .impls
            .iter()
            .find(|i| i.module_id == "b" && i.target_or_trait == "MyCap")
            .expect("ImplInfo for MyCap for TargetB");
        assert_eq!(cap_impl.for_type.as_deref(), Some("TargetB"));
        assert_eq!(cap_impl.uses, vec!["Alloc"]);
    }
}

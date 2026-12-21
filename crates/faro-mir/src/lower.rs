use crate::ir::{
    BlockId, ContractKind, LocalId, MatchTestKind, MirArg, MirCallee, MirComptimeSizeAssert,
    MirConst, MirContractClause, MirExternFn, MirFn, MirFnId, MirOldCapture, MirParam, MirProgram,
    MirStaticDef, MirStmt, MirStructDef, Operand, Place, Projection, Rvalue, Terminator,
};
use faro_check::CheckedWorkspace;
use faro_diag::Span;
use faro_syntax::ast::{
    ArmBody, Attr, AttrArg, BinaryOp, Block, CallArg, Contract, ContractClause, Expr, ExprKind,
    FnDecl, GenericParam, Item, ItemKind, LoopClause, MatchArm, Param, ParamMode, Pattern,
    PatternKind, RetType, Stmt, StmtKind, StructMember, StructMod, TypeExpr, UnaryOp,
};
use faro_types::symbols::{type_head_name, FnInfo, ParamInfo, SymbolTable};
use faro_types::ty::{PrimTy, Ty, ValueForm};
use faro_types::value_form::classify_ty;
use faro_types::TypeCheckOutput;
use std::collections::{BTreeSet, HashMap, HashSet};

/// Lowers a validated [`CheckedWorkspace`] into an executable [`MirProgram`].
pub fn lower_workspace(checked: &CheckedWorkspace) -> Result<MirProgram, String> {
    if !checked.diagnostics.is_empty() {
        return Err(format!(
            "cannot lower workspace with {} diagnostic(s)",
            checked.diagnostics.len()
        ));
    }
    let Some(typed) = checked.typed.as_ref() else {
        return Err("cannot lower workspace without type-check output".to_string());
    };

    let mut lowerer = Lowerer::new(typed);
    lowerer.register_workspace(&checked.parsed)?;
    lowerer.lower_workspace_bodies()?;
    Ok(lowerer.program)
}

#[derive(Debug, Clone)]
struct PendingFn {
    fn_id: MirFnId,
    module_id: String,
    inline_mod: Option<String>,
    type_params: Vec<String>,
    decl: FnDecl,
}

#[derive(Debug, Clone)]
struct PendingStructInvariant {
    struct_name: String,
    module_id: String,
    type_params: Vec<String>,
    expr: Expr,
    index: usize,
    span: Span,
}

#[derive(Debug, Clone)]
struct PendingInit {
    fn_id: MirFnId,
    module_id: String,
    expr: Expr,
    expected_ty: Ty,
}

struct Lowerer<'a> {
    typed: &'a TypeCheckOutput,
    program: MirProgram,
    top_fns: HashMap<(String, String), MirFnId>,
    pub_fns: HashMap<String, MirFnId>,
    inherent_methods: HashMap<(String, String), MirFnId>,
    trait_methods: HashMap<(String, String, String), MirFnId>,
    any_methods: HashMap<(String, String), MirFnId>,
    mod_fns: HashMap<(String, String), MirFnId>,
    pending_fns: Vec<PendingFn>,
    pending_invariants: Vec<PendingStructInvariant>,
    pending_inits: Vec<PendingInit>,
    closure_counter: usize,
}

impl<'a> Lowerer<'a> {
    fn new(typed: &'a TypeCheckOutput) -> Self {
        Self {
            typed,
            program: MirProgram::new(),
            top_fns: HashMap::new(),
            pub_fns: HashMap::new(),
            inherent_methods: HashMap::new(),
            trait_methods: HashMap::new(),
            any_methods: HashMap::new(),
            mod_fns: HashMap::new(),
            pending_fns: Vec::new(),
            pending_invariants: Vec::new(),
            pending_inits: Vec::new(),
            closure_counter: 0,
        }
    }

    fn symbols(&self) -> &SymbolTable {
        &self.typed.symbols
    }

    fn is_unique_ty(&self, ty: &Ty) -> bool {
        classify_ty(ty, self.symbols()).form == ValueForm::Unique
    }

    fn lookup_workspace_fn(&self, module_id: &str, name: &str) -> Option<MirFnId> {
        self.top_fns
            .get(&(module_id.to_string(), name.to_string()))
            .copied()
            .or_else(|| self.pub_fns.get(name).copied())
    }

    fn lookup_workspace_method(&self, owner: &str, method: &str) -> Option<MirFnId> {
        self.inherent_methods
            .get(&(owner.to_string(), method.to_string()))
            .copied()
            .or_else(|| {
                self.any_methods
                    .get(&(owner.to_string(), method.to_string()))
                    .copied()
            })
    }

    fn register_workspace(
        &mut self,
        files: &[(String, faro_syntax::ast::File)],
    ) -> Result<(), String> {
        let mut pending_discards: Vec<(String, MirFnId)> = Vec::new();
        for (module_id, file) in files {
            for item in &file.items {
                self.register_item(module_id, None, item, &mut pending_discards)?;
            }
        }
        for (owner, fn_id) in pending_discards {
            if let Some(sdef) = self.program.structs.get_mut(&owner) {
                sdef.discard_fn = Some(fn_id);
            }
        }
        Ok(())
    }

    fn register_item(
        &mut self,
        module_id: &str,
        inline_mod: Option<&str>,
        item: &Item,
        pending_discards: &mut Vec<(String, MirFnId)>,
    ) -> Result<(), String> {
        match &item.kind {
            ItemKind::Struct(s) => {
                let sinfo = self
                    .symbols()
                    .structs
                    .get(&s.name)
                    .ok_or_else(|| format!("missing StructInfo for `{}`", s.name))?;
                let fields = sinfo
                    .fields
                    .iter()
                    .map(|f| (f.name.clone(), default_ty(&f.ty)))
                    .collect();
                let struct_tps = sinfo.type_params.clone();
                let (is_packed, align) = parse_struct_attrs(&item.attrs);
                self.program.structs.insert(
                    s.name.clone(),
                    MirStructDef {
                        name: s.name.clone(),
                        module_id: module_id.to_string(),
                        is_pub: item.is_pub,
                        fields,
                        is_unique: s.modifier == StructMod::Unique,
                        is_repr_c: sinfo.is_repr_c,
                        is_packed,
                        align,
                        invariants: Vec::new(),
                        discard_fn: None,
                    },
                );
                let mut inv_idx = 0usize;
                for member in &s.members {
                    if let StructMember::Invariant(expr, span) = member {
                        self.pending_invariants.push(PendingStructInvariant {
                            struct_name: s.name.clone(),
                            module_id: module_id.to_string(),
                            type_params: struct_tps.clone(),
                            expr: expr.clone(),
                            index: inv_idx,
                            span: span.clone(),
                        });
                        inv_idx += 1;
                    }
                }
            }
            ItemKind::Enum(e) => {
                let variants = e.variants.iter().map(|v| v.name.clone()).collect();
                self.program.enums.insert(e.name.clone(), variants);
                if let Some(einfo) = self.symbols().enums.get(&e.name) {
                    let payloads = einfo
                        .variants
                        .iter()
                        .map(|(vname, tys)| (vname.clone(), tys.iter().map(default_ty).collect()))
                        .collect();
                    self.program.enum_payloads.insert(e.name.clone(), payloads);
                }
            }
            ItemKind::Const(c) => {
                let ty = self
                    .symbols()
                    .consts
                    .get(&c.name)
                    .map(|ci| default_ty(&ci.ty))
                    .unwrap_or(Ty::Error);
                let init_fn = MirFn::new(
                    format!("__const_{}", c.name),
                    module_id,
                    ty.clone(),
                    c.span.clone(),
                );
                let fn_id = self.program.alloc_fn(init_fn);
                self.program.consts.insert(c.name.clone(), fn_id);
                self.pending_inits.push(PendingInit {
                    fn_id,
                    module_id: module_id.to_string(),
                    expr: c.value.clone(),
                    expected_ty: ty,
                });
            }
            ItemKind::Static(s) => {
                let ty = self
                    .symbols()
                    .statics
                    .get(&s.name)
                    .map(|si| default_ty(&si.ty))
                    .unwrap_or(Ty::Error);
                let init_fn = MirFn::new(
                    format!("__static_{}", s.name),
                    module_id,
                    ty.clone(),
                    s.span.clone(),
                );
                let fn_id = self.program.alloc_fn(init_fn);
                self.program.statics.push(MirStaticDef {
                    name: s.name.clone(),
                    is_mut: s.is_mut,
                    ty: ty.clone(),
                    init_fn: fn_id,
                });
                self.pending_inits.push(PendingInit {
                    fn_id,
                    module_id: module_id.to_string(),
                    expr: s.value.clone(),
                    expected_ty: ty,
                });
            }
            ItemKind::Fn(f) => {
                let fn_attrs = parse_fn_attrs(&item.attrs);
                let finfo = if let Some(mname) = inline_mod {
                    self.symbols()
                        .mod_fns
                        .get(&(mname.to_string(), f.sig.name.clone()))
                        .cloned()
                } else {
                    self.symbols().lookup_fn(module_id, &f.sig.name).cloned()
                }
                .ok_or_else(|| format!("missing FnInfo for `{}`", f.sig.name))?;

                let mut func = self.build_mir_fn_shell(
                    &finfo,
                    module_id,
                    None,
                    None,
                    item.is_pub,
                    fn_attrs.is_test,
                    &f.span,
                );
                func.export_abi = fn_attrs.export_abi;
                func.section = fn_attrs.section;
                func.is_interrupt = fn_attrs.is_interrupt;
                func.is_panic_handler = fn_attrs.is_panic_handler;
                func.is_verify = fn_attrs.is_verify;
                let is_panic_handler = func.is_panic_handler;
                let fn_id = self.program.alloc_fn(func);
                if is_panic_handler {
                    self.program.panic_handler = Some(fn_id);
                }
                if let Some(mname) = inline_mod {
                    self.mod_fns
                        .insert((mname.to_string(), f.sig.name.clone()), fn_id);
                    self.program
                        .fn_by_key
                        .insert((mname.to_string(), f.sig.name.clone()), fn_id);
                    self.program
                        .fn_by_key
                        .insert((module_id.to_string(), f.sig.name.clone()), fn_id);
                } else {
                    self.top_fns
                        .insert((module_id.to_string(), f.sig.name.clone()), fn_id);
                    self.program
                        .fn_by_key
                        .insert((module_id.to_string(), f.sig.name.clone()), fn_id);
                    if item.is_pub {
                        self.pub_fns.insert(f.sig.name.clone(), fn_id);
                        self.program
                            .pub_fn_by_name
                            .insert(f.sig.name.clone(), fn_id);
                        if f.sig.name == "main" {
                            self.program.entry_main = Some(fn_id);
                        }
                    }
                }
                self.pending_fns.push(PendingFn {
                    fn_id,
                    module_id: module_id.to_string(),
                    inline_mod: inline_mod.map(str::to_string),
                    type_params: finfo.type_params.clone(),
                    decl: f.clone(),
                });
            }
            ItemKind::Impl(imp) => {
                let impl_tps: Vec<String> = imp
                    .generics
                    .iter()
                    .filter_map(|g| match g {
                        GenericParam::Type { name, .. } => Some(name.clone()),
                        GenericParam::Cap { .. } => None,
                    })
                    .collect();
                let self_ty_ast = imp.for_type.as_ref().unwrap_or(&imp.target_or_trait);
                let mut tmp_diags = Vec::new();
                let self_ty =
                    self.symbols()
                        .resolve_type_expr(self_ty_ast, &impl_tps, &mut tmp_diags);
                let owner = type_head_name(&self_ty).unwrap_or_else(|| self_ty.display());
                let trait_name = imp.for_type.as_ref().map(|_| match &imp.target_or_trait {
                    TypeExpr::Named { path, .. } => path.segments.join("."),
                    other => format!("{other:?}"),
                });

                for m in &imp.methods {
                    let minfo = self
                        .symbols()
                        .lookup_impl_method(trait_name.as_deref(), &owner, &m.func.sig.name)
                        .cloned()
                        .ok_or_else(|| {
                            format!("missing ImplMethod FnInfo `{}.{}`", owner, m.func.sig.name)
                        })?;
                    let fn_attrs = parse_fn_attrs(&m.attrs);
                    let mut func = self.build_mir_fn_shell(
                        &minfo,
                        module_id,
                        Some(owner.clone()),
                        trait_name.clone(),
                        m.is_pub,
                        false,
                        &m.func.span,
                    );
                    func.export_abi = fn_attrs.export_abi;
                    func.section = fn_attrs.section;
                    func.is_interrupt = fn_attrs.is_interrupt;
                    func.is_panic_handler = fn_attrs.is_panic_handler;
                    func.is_verify = fn_attrs.is_verify;
                    let is_panic_handler = func.is_panic_handler;
                    let fn_id = self.program.alloc_fn(func);
                    if is_panic_handler {
                        self.program.panic_handler = Some(fn_id);
                    }
                    if let Some(ref tname) = trait_name {
                        self.trait_methods.insert(
                            (tname.clone(), owner.clone(), m.func.sig.name.clone()),
                            fn_id,
                        );
                        self.program.fn_by_key.insert(
                            (
                                MirProgram::trait_impl_scope(tname, &owner),
                                m.func.sig.name.clone(),
                            ),
                            fn_id,
                        );
                        if self.symbols().caps.contains_key(tname) {
                            self.program
                                .cap_impls
                                .entry((tname.clone(), owner.clone()))
                                .or_default()
                                .insert(m.func.sig.name.clone(), fn_id);
                        }
                        self.any_methods
                            .entry((owner.clone(), m.func.sig.name.clone()))
                            .or_insert(fn_id);
                        self.program
                            .fn_by_key
                            .entry((owner.clone(), m.func.sig.name.clone()))
                            .or_insert(fn_id);
                    } else {
                        self.inherent_methods
                            .insert((owner.clone(), m.func.sig.name.clone()), fn_id);
                        self.any_methods
                            .insert((owner.clone(), m.func.sig.name.clone()), fn_id);
                        self.program
                            .fn_by_key
                            .insert((owner.clone(), m.func.sig.name.clone()), fn_id);
                    }
                    if m.func.sig.name == "discard" {
                        pending_discards.push((owner.clone(), fn_id));
                    }
                    self.pending_fns.push(PendingFn {
                        fn_id,
                        module_id: module_id.to_string(),
                        inline_mod: inline_mod.map(str::to_string),
                        type_params: minfo.type_params.clone(),
                        decl: m.func.clone(),
                    });
                }
            }
            ItemKind::Mod(m) => {
                if let Some(items) = &m.items {
                    let mod_id = format!("{module_id}::{}", m.name);
                    for sub in items {
                        self.register_item(&mod_id, Some(&m.name), sub, pending_discards)?;
                    }
                }
            }
            ItemKind::Extern(ext) => {
                let abi = unescape_str_lit(&ext.abi);
                for sig in &ext.sigs {
                    let (params, ret_ty) = if let Some(finfo) =
                        self.symbols().fns.get(&sig.name).filter(|fi| fi.is_extern)
                    {
                        let params = finfo
                            .params
                            .iter()
                            .map(|p| {
                                (
                                    p.name.clone().unwrap_or_else(|| "arg".to_string()),
                                    p.mode,
                                    default_ty(&p.ty),
                                )
                            })
                            .collect();
                        (params, default_ty(&finfo.ret.ty))
                    } else {
                        let mut tmp_diags = Vec::new();
                        let params = sig
                            .params
                            .iter()
                            .filter_map(|p| match p {
                                Param::Named { mode, name, ty, .. } => Some((
                                    name.clone(),
                                    *mode,
                                    default_ty(&self.symbols().resolve_type_expr(
                                        ty,
                                        &[],
                                        &mut tmp_diags,
                                    )),
                                )),
                                Param::SelfParam { .. } => None,
                            })
                            .collect();
                        let ret = default_ty(
                            &self
                                .symbols()
                                .resolve_ret_type(&sig.ret, &[], &mut tmp_diags)
                                .ty,
                        );
                        (params, ret)
                    };
                    self.program.extern_fns.push(MirExternFn {
                        name: sig.name.clone(),
                        abi: abi.clone(),
                        params,
                        ret_ty,
                        span: sig.span.clone(),
                    });
                }
            }
            ItemKind::Comptime(block) => {
                for stmt in &block.stmts {
                    if let Some(assert_item) = extract_comptime_size_assert(stmt) {
                        self.program.comptime_asserts.push(assert_item);
                    }
                }
            }
            ItemKind::Trait(_) | ItemKind::Cap(_) | ItemKind::TypeAlias(_) | ItemKind::Use(_) => {}
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn build_mir_fn_shell(
        &self,
        info: &FnInfo,
        module_id: &str,
        owner: Option<String>,
        impl_trait: Option<String>,
        is_pub: bool,
        is_test: bool,
        span: &Span,
    ) -> MirFn {
        let mut func = MirFn::new(
            info.name.clone(),
            module_id,
            default_ty(&info.ret.ty),
            span.clone(),
        );
        func.owner = owner;
        func.impl_trait = impl_trait;
        func.is_pub = is_pub;
        func.is_test = is_test;
        func.is_fallible = !info.ret.errors.is_empty();
        let is_discard_fn = func.owner.is_some() && info.name == "discard";

        for p in &info.params {
            let pname = p.name.clone().unwrap_or_else(|| "self".to_string());
            let pty = default_ty(&p.ty);
            let is_mut = p.mode == ParamMode::Inout;
            let is_unique = p.mode == ParamMode::Take
                && self.is_unique_ty(&pty)
                && !(is_discard_fn && p.is_self);
            let local = func.alloc_local(Some(pname.clone()), pty.clone(), is_mut, is_unique);
            func.params.push(MirParam {
                local,
                name: pname,
                mode: p.mode,
                ty: pty,
            });
        }
        func
    }

    fn lower_workspace_bodies(&mut self) -> Result<(), String> {
        let invariants = std::mem::take(&mut self.pending_invariants);
        for inv in invariants {
            self.lower_struct_invariant(inv)?;
        }

        let inits = std::mem::take(&mut self.pending_inits);
        for init in inits {
            self.lower_init_expr(init)?;
        }

        let fns = std::mem::take(&mut self.pending_fns);
        for pfn in fns {
            self.lower_pending_fn(pfn)?;
        }
        Ok(())
    }

    fn lower_struct_invariant(&mut self, inv: PendingStructInvariant) -> Result<(), String> {
        let Some(sdef) = self.program.structs.get(&inv.struct_name).cloned() else {
            return Err(format!(
                "missing struct `{}` for invariant",
                inv.struct_name
            ));
        };
        let self_ty = Ty::Named {
            name: inv.struct_name.clone(),
            args: vec![],
        };
        let mut func = MirFn::new(
            format!("{}::invariant#{}", inv.struct_name, inv.index),
            &inv.module_id,
            Ty::Prim(PrimTy::Bool),
            inv.span.clone(),
        );
        func.owner = Some(inv.struct_name.clone());
        let self_local = func.alloc_local(Some("self".into()), self_ty.clone(), false, false);
        func.params.push(MirParam {
            local: self_local,
            name: "self".into(),
            mode: ParamMode::Borrow,
            ty: self_ty,
        });

        let field_names: HashSet<String> = sdef.fields.iter().map(|(n, _)| n.clone()).collect();
        let fn_name = func.name.clone();
        let mut fl = FnLowerer::new(self, func, inv.module_id, None, fn_name, inv.type_params);
        fl.struct_invariant_fields = Some((self_local, field_names));
        fl.seed_params_scope();
        let val = fl.lower_expr(&inv.expr, Some(&Ty::Prim(PrimTy::Bool)))?;
        if let Some(bb) = fl.cur_bb {
            let ret_val = val.unwrap_or(Operand::Const(MirConst::Bool(true)));
            fl.func.set_terminator(bb, Terminator::Return(ret_val));
        }
        let finished = fl.func;
        let eval_fn = self.program.alloc_fn(finished);
        if let Some(sd) = self.program.structs.get_mut(&inv.struct_name) {
            sd.invariants.push(MirContractClause {
                kind: ContractKind::LoopInvariant,
                index: inv.index,
                label: expr_label(&inv.expr),
                eval_fn,
                span: inv.span,
            });
        }
        Ok(())
    }

    fn lower_init_expr(&mut self, init: PendingInit) -> Result<(), String> {
        let func = self.program.fns[init.fn_id.0].clone();
        let fn_name = func.name.clone();
        let mut fl = FnLowerer::new(self, func, init.module_id, None, fn_name, Vec::new());
        fl.scopes.push(LexScope::default());
        let val = fl.lower_expr(&init.expr, Some(&init.expected_ty))?;
        if let Some(bb) = fl.cur_bb {
            let ret_val = val.unwrap_or(Operand::Const(MirConst::Unit));
            fl.func.set_terminator(bb, Terminator::Return(ret_val));
        }
        let finished = fl.func;
        self.program.fns[init.fn_id.0] = finished;
        Ok(())
    }

    fn lower_pending_fn(&mut self, pfn: PendingFn) -> Result<(), String> {
        let mut func = self.program.fns[pfn.fn_id.0].clone();
        let base_name = if let Some(ref owner) = func.owner {
            format!("{owner}.{}", func.name)
        } else {
            func.name.clone()
        };

        if let Some(ref contract) = pfn.decl.contract {
            let lowered = self.lower_contract(
                contract,
                &base_name,
                &pfn.module_id,
                pfn.inline_mod.as_deref(),
                &pfn.type_params,
                &func.params,
                &func.ret_ty,
                &pfn.decl.sig.ret,
            )?;
            func.requires = lowered.requires;
            func.ensures = lowered.ensures;
            func.onfails = lowered.onfails;
            func.old_captures = lowered.old_captures;
        }

        let mut fl = FnLowerer::new(
            self,
            func,
            pfn.module_id.clone(),
            pfn.inline_mod.clone(),
            base_name,
            pfn.type_params,
        );
        fl.compute_exit_invariant_checks();
        fl.seed_params_scope();

        let is_value_body =
            fl.func.ret_ty != Ty::Prim(PrimTy::Unit) && fl.func.ret_ty != Ty::Prim(PrimTy::Never);
        let ret_hint = if is_value_body {
            Some(fl.func.ret_ty.clone())
        } else {
            None
        };
        let body_val = fl.lower_block(&pfn.decl.body, is_value_body, ret_hint.as_ref())?;
        if let Some(bb) = fl.cur_bb {
            if fl.func.ret_ty == Ty::Prim(PrimTy::Never) {
                fl.func.set_terminator(bb, Terminator::Unreachable);
            } else {
                let ret_op = if fl.func.ret_ty == Ty::Prim(PrimTy::Unit) {
                    Operand::Const(MirConst::Unit)
                } else {
                    body_val.unwrap_or(Operand::Const(MirConst::Unit))
                };
                fl.emit_exit_invariant_checks(Some(&ret_op), &pfn.decl.body.span);
                if let Some(bb_after) = fl.cur_bb {
                    fl.func.set_terminator(bb_after, Terminator::Return(ret_op));
                }
            }
        }
        let finished = fl.func;
        self.program.fns[pfn.fn_id.0] = finished;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_contract(
        &mut self,
        contract: &Contract,
        base_name: &str,
        module_id: &str,
        inline_mod: Option<&str>,
        type_params: &[String],
        enclosing_params: &[MirParam],
        enclosing_ret_ty: &Ty,
        ast_ret: &Option<RetType>,
    ) -> Result<LoweredContract, String> {
        let mut requires = Vec::new();
        let mut ensures = Vec::new();
        let mut onfails = Vec::new();
        let mut old_bag = OldCaptureBag {
            enclosing_params: enclosing_params.to_vec(),
            base_name: base_name.to_string(),
            module_id: module_id.to_string(),
            inline_mod: inline_mod.map(str::to_string),
            type_params: type_params.to_vec(),
            captures: Vec::new(),
            map: HashMap::new(),
        };

        let err_ty = resolve_contract_err_ty(self.symbols(), ast_ret);

        for clause in &contract.clauses {
            match clause {
                ContractClause::Require(expr, span) => {
                    let idx = requires.len();
                    let (eval_fn, _) = self.lower_contract_clause_fn(
                        ContractKind::Require,
                        idx,
                        base_name,
                        module_id,
                        inline_mod,
                        type_params,
                        enclosing_params,
                        None,
                        expr,
                        span,
                        None,
                    )?;
                    requires.push(MirContractClause {
                        kind: ContractKind::Require,
                        index: idx,
                        label: expr_label(expr),
                        eval_fn,
                        span: span.clone(),
                    });
                }
                ContractClause::Ensure(expr, span) => {
                    let idx = ensures.len();
                    let (eval_fn, returned_bag) = self.lower_contract_clause_fn(
                        ContractKind::Ensure,
                        idx,
                        base_name,
                        module_id,
                        inline_mod,
                        type_params,
                        enclosing_params,
                        Some(("result", enclosing_ret_ty.clone())),
                        expr,
                        span,
                        Some(old_bag),
                    )?;
                    old_bag = returned_bag.expect("old_bag returned");
                    ensures.push(MirContractClause {
                        kind: ContractKind::Ensure,
                        index: idx,
                        label: expr_label(expr),
                        eval_fn,
                        span: span.clone(),
                    });
                }
                ContractClause::Onfail(expr, span) => {
                    let idx = onfails.len();
                    let (eval_fn, returned_bag) = self.lower_contract_clause_fn(
                        ContractKind::Onfail,
                        idx,
                        base_name,
                        module_id,
                        inline_mod,
                        type_params,
                        enclosing_params,
                        Some(("err", err_ty.clone())),
                        expr,
                        span,
                        Some(old_bag),
                    )?;
                    old_bag = returned_bag.expect("old_bag returned");
                    onfails.push(MirContractClause {
                        kind: ContractKind::Onfail,
                        index: idx,
                        label: expr_label(expr),
                        eval_fn,
                        span: span.clone(),
                    });
                }
            }
        }

        Ok(LoweredContract {
            requires,
            ensures,
            onfails,
            old_captures: old_bag.captures,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_contract_clause_fn(
        &mut self,
        kind: ContractKind,
        index: usize,
        base_name: &str,
        module_id: &str,
        inline_mod: Option<&str>,
        type_params: &[String],
        enclosing_params: &[MirParam],
        extra_param: Option<(&str, Ty)>,
        expr: &Expr,
        span: &Span,
        old_bag: Option<OldCaptureBag>,
    ) -> Result<(MirFnId, Option<OldCaptureBag>), String> {
        let fn_name = format!("{base_name}::{}#{index}", kind.as_str());
        let mut func = MirFn::new(
            fn_name.clone(),
            module_id,
            Ty::Prim(PrimTy::Bool),
            span.clone(),
        );
        for p in enclosing_params {
            let local = func.alloc_local(Some(p.name.clone()), p.ty.clone(), false, false);
            func.params.push(MirParam {
                local,
                name: p.name.clone(),
                mode: ParamMode::Borrow,
                ty: p.ty.clone(),
            });
        }
        if let Some((ename, ety)) = extra_param {
            let local = func.alloc_local(Some(ename.to_string()), ety.clone(), false, false);
            func.params.push(MirParam {
                local,
                name: ename.to_string(),
                mode: ParamMode::Borrow,
                ty: ety,
            });
        }

        let mut fl = FnLowerer::new(
            self,
            func,
            module_id.to_string(),
            inline_mod.map(str::to_string),
            fn_name,
            type_params.to_vec(),
        );
        fl.old_bag = old_bag;
        fl.seed_params_scope();
        let val = fl.lower_expr(expr, Some(&Ty::Prim(PrimTy::Bool)))?;
        if let Some(bb) = fl.cur_bb {
            let ret_op = val.unwrap_or(Operand::Const(MirConst::Bool(true)));
            fl.func.set_terminator(bb, Terminator::Return(ret_op));
        }
        let returned_bag = fl.old_bag.take();
        let finished = fl.func;
        let id = self.program.alloc_fn(finished);
        Ok((id, returned_bag))
    }
}

type StaticWritebacks = Vec<(String, LocalId)>;
type LoweredArgs = (Vec<MirArg>, StaticWritebacks);
type ResolvedCall = (MirCallee, Vec<MirArg>, StaticWritebacks);

struct LoweredContract {
    requires: Vec<MirContractClause>,
    ensures: Vec<MirContractClause>,
    onfails: Vec<MirContractClause>,
    old_captures: Vec<MirOldCapture>,
}

#[derive(Debug, Clone, Default)]
struct LexScope {
    bindings: HashMap<String, LocalId>,
    live_uniques: Vec<LocalId>,
    cap_depth: usize,
    cap_static_writebacks: Vec<(String, LocalId)>,
}

#[derive(Debug, Clone)]
struct LoopTarget {
    break_bb: BlockId,
    continue_bb: BlockId,
    scope_depth: usize,
    has_break: bool,
    break_live_uniques: Vec<Vec<Vec<LocalId>>>,
}

#[derive(Debug, Clone)]
struct OldCaptureBag {
    enclosing_params: Vec<MirParam>,
    base_name: String,
    module_id: String,
    inline_mod: Option<String>,
    type_params: Vec<String>,
    captures: Vec<MirOldCapture>,
    map: HashMap<String, String>,
}

struct FnLowerer<'a, 'b> {
    lowerer: &'a mut Lowerer<'b>,
    func: MirFn,
    cur_bb: Option<BlockId>,
    current_module: String,
    inline_mod: Option<String>,
    fn_label: String,
    type_params: Vec<String>,
    scopes: Vec<LexScope>,
    auto_deref_locals: HashSet<LocalId>,
    loop_stack: Vec<LoopTarget>,
    struct_invariant_fields: Option<(LocalId, HashSet<String>)>,
    old_bag: Option<OldCaptureBag>,
    exit_invariant_params: Vec<(LocalId, ParamMode, String)>,
    ret_invariant_struct: Option<String>,
}

impl<'a, 'b> FnLowerer<'a, 'b> {
    fn new(
        lowerer: &'a mut Lowerer<'b>,
        func: MirFn,
        current_module: String,
        inline_mod: Option<String>,
        fn_label: String,
        type_params: Vec<String>,
    ) -> Self {
        let entry = func.entry_block();
        Self {
            lowerer,
            func,
            cur_bb: Some(entry),
            current_module,
            inline_mod,
            fn_label,
            type_params,
            scopes: Vec::new(),
            auto_deref_locals: HashSet::new(),
            loop_stack: Vec::new(),
            struct_invariant_fields: None,
            old_bag: None,
            exit_invariant_params: Vec::new(),
            ret_invariant_struct: None,
        }
    }

    fn compute_exit_invariant_checks(&mut self) {
        let cur_mod = self.current_module.clone();
        let is_discard_fn = self.func.owner.is_some() && self.func.name == "discard";
        for p in &self.func.params {
            if matches!(p.mode, ParamMode::Inout | ParamMode::Take)
                && !(is_discard_fn && p.mode == ParamMode::Take && p.name == "self")
            {
                if let Some(sname) = type_head_name(&p.ty) {
                    if let Some(sd) = self.lowerer.program.structs.get(&sname) {
                        if sd.module_id == cur_mod && !sd.invariants.is_empty() {
                            self.exit_invariant_params.push((p.local, p.mode, sname));
                        }
                    }
                }
            }
        }
        if let Some(sname) = type_head_name(&self.func.ret_ty) {
            if let Some(sd) = self.lowerer.program.structs.get(&sname) {
                if sd.module_id == cur_mod && !sd.invariants.is_empty() {
                    self.ret_invariant_struct = Some(sname);
                }
            }
        }
    }

    fn is_live_unique(&self, local: LocalId) -> bool {
        self.scopes
            .iter()
            .any(|scope| scope.live_uniques.contains(&local))
    }

    fn emit_exit_invariant_checks(&mut self, ret_op: Option<&Operand>, span: &Span) {
        let checks = self.exit_invariant_params.clone();
        for (local, mode, sname) in checks {
            if mode == ParamMode::Take
                && self.func.locals[local.0].is_unique
                && !self.is_live_unique(local)
            {
                continue;
            }
            self.push_stmt(MirStmt::InvariantCheck {
                type_name: sname,
                value: Operand::Copy(Place::local(local)),
                is_ctor: false,
                span: span.clone(),
            });
        }
        if let (Some(ret_op), Some(sname)) = (ret_op, self.ret_invariant_struct.clone()) {
            if matches!(ret_op, Operand::Copy(_) | Operand::Move(_)) {
                let copy_op = match ret_op {
                    Operand::Copy(p) | Operand::Move(p) => Operand::Copy(p.clone()),
                    Operand::Const(c) => Operand::Const(c.clone()),
                };
                self.push_stmt(MirStmt::InvariantCheck {
                    type_name: sname,
                    value: copy_op,
                    is_ctor: false,
                    span: span.clone(),
                });
            }
        }
    }

    fn seed_params_scope(&mut self) {
        let mut scope = LexScope::default();
        for p in &self.func.params {
            scope.bindings.insert(p.name.clone(), p.local);
            if self.func.locals[p.local.0].is_unique {
                scope.live_uniques.push(p.local);
            }
        }
        self.scopes.push(scope);
    }

    fn push_scope(&mut self) {
        self.scopes.push(LexScope::default());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn push_stmt(&mut self, stmt: MirStmt) {
        if let Some(bb) = self.cur_bb {
            self.func.push_stmt(bb, stmt);
        }
    }

    fn set_terminator(&mut self, term: Terminator) {
        if let Some(bb) = self.cur_bb.take() {
            self.func.set_terminator(bb, term);
        }
    }

    fn lookup_local(&self, name: &str) -> Option<LocalId> {
        for scope in self.scopes.iter().rev() {
            if let Some(&id) = scope.bindings.get(name) {
                return Some(id);
            }
        }
        None
    }

    fn bind_local(&mut self, name: String, local: LocalId) {
        let is_unique = self.func.locals[local.0].is_unique;
        if let Some(scope) = self.scopes.last_mut() {
            scope.bindings.insert(name, local);
            if is_unique {
                scope.live_uniques.push(local);
            }
        }
    }

    fn local_place(&self, local: LocalId) -> Place {
        if self.auto_deref_locals.contains(&local) {
            Place::local(local).with_projection(Projection::Deref)
        } else {
            Place::local(local)
        }
    }

    fn mark_consumed(&mut self, local: LocalId) {
        for scope in self.scopes.iter_mut().rev() {
            if let Some(pos) = scope.live_uniques.iter().rposition(|&id| id == local) {
                scope.live_uniques.remove(pos);
                return;
            }
        }
    }

    fn mark_live(&mut self, local: LocalId) {
        if !self.func.locals[local.0].is_unique {
            return;
        }
        for scope in self.scopes.iter_mut().rev() {
            if scope.bindings.values().any(|&id| id == local) {
                if !scope.live_uniques.contains(&local) {
                    scope.live_uniques.push(local);
                }
                return;
            }
        }
    }

    fn operand_for_place(&mut self, place: Place, moving: bool) -> Operand {
        let is_unique = self.func.locals[place.local.0].is_unique;
        if moving && is_unique && place.projections.is_empty() {
            self.mark_consumed(place.local);
            Operand::Move(place)
        } else {
            Operand::Copy(place)
        }
    }

    fn snapshot_live_uniques(&self) -> Vec<Vec<LocalId>> {
        self.scopes.iter().map(|s| s.live_uniques.clone()).collect()
    }

    fn restore_live_uniques(&mut self, snap: &[Vec<LocalId>]) {
        for (scope, saved) in self.scopes.iter_mut().zip(snap.iter()) {
            scope.live_uniques = saved.clone();
        }
    }

    fn intersect_live_uniques(&mut self, base_len: usize, branches: &[Vec<Vec<LocalId>>]) {
        if branches.is_empty() {
            return;
        }
        for i in 0..base_len.min(self.scopes.len()) {
            let mut merged = branches[0][i].clone();
            merged.retain(|id| branches[1..].iter().all(|b| b[i].contains(id)));
            self.scopes[i].live_uniques = merged;
        }
    }

    fn emit_pop_caps_to(&mut self, target_depth: usize) {
        let mut stmts = Vec::new();
        for scope in self.scopes[target_depth..].iter().rev() {
            for _ in 0..scope.cap_depth {
                stmts.push(MirStmt::PopCap);
            }
            for (sname, tmp_local) in &scope.cap_static_writebacks {
                stmts.push(MirStmt::WriteStatic {
                    name: sname.clone(),
                    value: Operand::Copy(Place::local(*tmp_local)),
                });
            }
        }
        for stmt in stmts {
            self.push_stmt(stmt);
        }
    }

    /// Emits `DiscardUnique` (innermost-to-outermost, reverse declaration order) interleaved
    /// with `PopCap` (plus any `static mut` write-backs) for each scope so `discard()` runs under
    /// any `with` capabilities in scope.
    fn emit_fail_cleanup(&mut self, span: &Span) {
        let mut stmts = Vec::new();
        for scope in self.scopes.iter().rev() {
            for &local in scope.live_uniques.iter().rev() {
                stmts.push(MirStmt::DiscardUnique {
                    local,
                    span: span.clone(),
                });
            }
            for _ in 0..scope.cap_depth {
                stmts.push(MirStmt::PopCap);
            }
            for (sname, tmp_local) in &scope.cap_static_writebacks {
                stmts.push(MirStmt::WriteStatic {
                    name: sname.clone(),
                    value: Operand::Copy(Place::local(*tmp_local)),
                });
            }
        }
        for stmt in stmts {
            self.push_stmt(stmt);
        }
    }

    fn emit_return_value(&mut self, val: Operand, ret_ty: Ty, span: &Span) {
        let ret_op = match val {
            Operand::Const(_) => val,
            other => {
                let tmp = self.alloc_temp_untracked(ret_ty);
                self.push_stmt(MirStmt::Assign(tmp.clone(), Rvalue::Use(other)));
                Operand::Move(tmp)
            }
        };
        self.emit_pop_caps_to(0);
        self.emit_exit_invariant_checks(Some(&ret_op), span);
        self.set_terminator(Terminator::Return(ret_op));
    }

    fn emit_fail_value(&mut self, err_val: Operand, err_ty: Ty, span: &Span) {
        let err_op = match err_val {
            Operand::Const(_) => err_val,
            other => {
                let tmp = self.alloc_temp_untracked(err_ty);
                self.push_stmt(MirStmt::Assign(tmp.clone(), Rvalue::Use(other)));
                Operand::Move(tmp)
            }
        };
        self.emit_exit_invariant_checks(None, span);
        self.emit_fail_cleanup(span);
        self.set_terminator(Terminator::Fail(err_op));
    }

    fn raw_expr_ty(&self, expr: &Expr) -> Option<Ty> {
        self.lowerer
            .typed
            .expr_types
            .get(&(expr.span.file.clone(), expr.span.start, expr.span.end))
            .cloned()
    }

    fn expr_ty(&self, expr: &Expr) -> Ty {
        let mut cur = expr;
        loop {
            if let Some(t) = self.raw_expr_ty(cur) {
                return default_ty(&t);
            }
            if let ExprKind::Tuple(elems) = &cur.kind {
                if elems.len() == 1 {
                    cur = &elems[0];
                    continue;
                }
            }
            return Ty::Error;
        }
    }

    fn expr_has_errors(&self, expr: &Expr) -> bool {
        let mut cur = expr;
        loop {
            if self
                .lowerer
                .typed
                .expr_errors
                .get(&(cur.span.file.clone(), cur.span.start, cur.span.end))
                .is_some_and(|e| !e.is_empty())
            {
                return true;
            }
            if let ExprKind::Tuple(elems) = &cur.kind {
                if elems.len() == 1 {
                    cur = &elems[0];
                    continue;
                }
            }
            return false;
        }
    }

    fn raw_expr_errors(&self, expr: &Expr) -> Option<BTreeSet<String>> {
        let mut cur = expr;
        loop {
            if let Some(errs) = self.lowerer.typed.expr_errors.get(&(
                cur.span.file.clone(),
                cur.span.start,
                cur.span.end,
            )) {
                if !errs.is_empty() {
                    return Some(errs.clone());
                }
            }
            if let ExprKind::Tuple(elems) = &cur.kind {
                if elems.len() == 1 {
                    cur = &elems[0];
                    continue;
                }
            }
            return None;
        }
    }

    fn alloc_temp_untracked(&mut self, ty: Ty) -> Place {
        let ty = default_ty(&ty);
        let is_unique = self.lowerer.is_unique_ty(&ty);
        let id = self.func.alloc_local(None, ty, true, is_unique);
        Place::local(id)
    }

    fn track_unique(&mut self, local: LocalId) {
        if !self.func.locals[local.0].is_unique {
            return;
        }
        if let Some(scope) = self.scopes.last_mut() {
            if !scope.live_uniques.contains(&local) {
                scope.live_uniques.push(local);
            }
        }
    }

    fn materialize_rvalue(&mut self, rvalue: Rvalue, ty: Ty) -> Operand {
        let dst = self.alloc_temp_untracked(ty);
        self.push_stmt(MirStmt::Assign(dst.clone(), rvalue));
        self.track_unique(dst.local);
        self.operand_for_place(dst, true)
    }

    /// Evaluates an expression that will be moved into a sibling slot (tuple/array/struct/call arg),
    /// keeping any owned `unique` local/temp in `live_uniques` until `flush_pending_consume` runs
    /// after all sibling arguments have been evaluated without unwinding.
    fn eval_pending_unique_arg(
        &mut self,
        expr: &Expr,
        expected: Option<&Ty>,
        is_take: bool,
        pending_consume: &mut Vec<LocalId>,
    ) -> Result<Option<Operand>, String> {
        if !is_take {
            return self.lower_expr(expr, expected);
        }
        let cur = unwrap_parens(expr);
        match &cur.kind {
            ExprKind::Ident(name) => {
                if let Some(id) = self.lookup_local(name) {
                    let place = self.local_place(id);
                    if self.func.locals[place.local.0].is_unique && place.projections.is_empty() {
                        pending_consume.push(place.local);
                        return Ok(Some(Operand::Move(place)));
                    }
                    return Ok(Some(Operand::Copy(place)));
                }
            }
            ExprKind::SelfRef => {
                if let Some(id) = self.lookup_local("self") {
                    let place = self.local_place(id);
                    if self.func.locals[place.local.0].is_unique && place.projections.is_empty() {
                        pending_consume.push(place.local);
                        return Ok(Some(Operand::Move(place)));
                    }
                    return Ok(Some(Operand::Copy(place)));
                }
            }
            _ => {}
        }
        let op = match self.lower_expr(cur, expected)? {
            Some(v) => v,
            None => return Ok(None),
        };
        if let Operand::Move(ref place) = op {
            if self.func.locals[place.local.0].is_unique && place.projections.is_empty() {
                self.track_unique(place.local);
                pending_consume.push(place.local);
            }
        }
        Ok(Some(op))
    }

    fn flush_pending_consume(&mut self, pending: &[LocalId]) {
        for &local in pending {
            self.mark_consumed(local);
        }
    }

    fn lower_block(
        &mut self,
        block: &Block,
        is_value_expr: bool,
        expected: Option<&Ty>,
    ) -> Result<Option<Operand>, String> {
        self.push_scope();
        let len = block.stmts.len();
        let mut tail_val = None;
        for (idx, stmt) in block.stmts.iter().enumerate() {
            if self.cur_bb.is_none() {
                break;
            }
            let is_last = idx + 1 == len;
            let tail_exp = if is_last && is_value_expr {
                expected
            } else {
                None
            };
            let val = self.lower_stmt(stmt, is_last && is_value_expr, tail_exp)?;
            if is_last && is_value_expr {
                tail_val = val;
            }
        }
        self.pop_scope();
        if self.cur_bb.is_none() {
            return Ok(None);
        }
        Ok(if is_value_expr {
            Some(tail_val.unwrap_or(Operand::Const(MirConst::Unit)))
        } else {
            None
        })
    }

    fn lower_stmt(
        &mut self,
        stmt: &Stmt,
        is_tail_value: bool,
        tail_expected: Option<&Ty>,
    ) -> Result<Option<Operand>, String> {
        match &stmt.kind {
            StmtKind::Let {
                is_mut,
                pattern,
                ty,
                value,
            } => {
                let annot_ty = ty.as_ref().map(|te| {
                    let mut tmp = Vec::new();
                    default_ty(&self.lowerer.symbols().resolve_type_expr(
                        te,
                        &self.type_params,
                        &mut tmp,
                    ))
                });
                let val_ty = annot_ty.clone().unwrap_or_else(|| self.expr_ty(value));
                let val_op = self.lower_expr_moved_if_unique(value, annot_ty.as_ref())?;
                if self.cur_bb.is_none() {
                    return Ok(None);
                }
                self.bind_let_pattern(pattern, val_op, &val_ty, *is_mut)?;
                Ok(None)
            }
            StmtKind::Return(opt_expr) => {
                let ret_ty = self.func.ret_ty.clone();
                let val = match opt_expr {
                    Some(e) => {
                        let v = self.lower_expr_moved_if_unique(e, Some(&ret_ty))?;
                        if self.cur_bb.is_none() {
                            return Ok(None);
                        }
                        v
                    }
                    None => Operand::Const(MirConst::Unit),
                };
                self.emit_return_value(val, ret_ty, &stmt.span);
                Ok(None)
            }
            StmtKind::Fail(expr) => {
                let err_val = self.lower_expr_moved_if_unique(expr, None)?;
                if self.cur_bb.is_none() {
                    return Ok(None);
                }
                let err_ty = self.expr_ty(expr);
                self.emit_fail_value(err_val, err_ty, &stmt.span);
                Ok(None)
            }
            StmtKind::Break => {
                self.emit_loop_break()?;
                Ok(None)
            }
            StmtKind::Continue => {
                self.emit_loop_continue()?;
                Ok(None)
            }
            StmtKind::While {
                cond,
                clauses,
                body,
            } => {
                let header_bb = self.func.alloc_block();
                let body_bb = self.func.alloc_block();
                let exit_bb = self.func.alloc_block();

                self.set_terminator(Terminator::Goto(header_bb));
                self.cur_bb = Some(header_bb);

                let mut inv_idx = 0usize;
                for clause in clauses {
                    if let LoopClause::Invariant(inv_expr, sp) = clause {
                        let inv_op =
                            match self.lower_expr(inv_expr, Some(&Ty::Prim(PrimTy::Bool)))? {
                                Some(v) => v,
                                None => return Ok(None),
                            };
                        self.push_stmt(MirStmt::ContractCheck {
                            kind: ContractKind::LoopInvariant,
                            index: inv_idx,
                            label: expr_label(inv_expr),
                            cond: inv_op,
                            loop_header: None,
                            span: sp.clone(),
                        });
                        inv_idx += 1;
                    }
                }

                let cond_op = match self.lower_expr(cond, Some(&Ty::Prim(PrimTy::Bool)))? {
                    Some(v) => v,
                    None => return Ok(None),
                };
                let header_live = self.snapshot_live_uniques();
                self.set_terminator(Terminator::Branch {
                    cond: cond_op,
                    then_bb: body_bb,
                    else_bb: exit_bb,
                });

                self.cur_bb = Some(body_bb);
                let mut dec_idx = 0usize;
                for clause in clauses {
                    if let LoopClause::Decreases(dec_expr, sp) = clause {
                        let dec_op = match self.lower_expr(dec_expr, None)? {
                            Some(v) => v,
                            None => return Ok(None),
                        };
                        self.push_stmt(MirStmt::ContractCheck {
                            kind: ContractKind::LoopDecreases,
                            index: dec_idx,
                            label: expr_label(dec_expr),
                            cond: dec_op,
                            loop_header: Some(header_bb),
                            span: sp.clone(),
                        });
                        dec_idx += 1;
                    }
                }

                self.loop_stack.push(LoopTarget {
                    break_bb: exit_bb,
                    continue_bb: header_bb,
                    scope_depth: self.scopes.len(),
                    has_break: false,
                    break_live_uniques: Vec::new(),
                });
                self.lower_block(body, false, None)?;
                let loop_target = self.loop_stack.pop().expect("loop target pushed");
                if self.cur_bb.is_some() {
                    self.set_terminator(Terminator::Goto(header_bb));
                }

                let cond_is_true = matches!(unwrap_parens(cond).kind, ExprKind::Bool(true));
                if cond_is_true && !loop_target.has_break {
                    self.func.set_terminator(exit_bb, Terminator::Unreachable);
                    self.cur_bb = None;
                } else if cond_is_true {
                    self.restore_live_uniques(&header_live);
                    self.intersect_live_uniques(self.scopes.len(), &loop_target.break_live_uniques);
                    self.cur_bb = Some(exit_bb);
                } else {
                    self.restore_live_uniques(&header_live);
                    let mut exits = vec![header_live];
                    exits.extend(loop_target.break_live_uniques);
                    self.intersect_live_uniques(self.scopes.len(), &exits);
                    self.cur_bb = Some(exit_bb);
                }
                Ok(None)
            }
            StmtKind::For {
                is_inout,
                pattern,
                iter,
                body,
            } => {
                self.lower_for(*is_inout, pattern, iter, body)?;
                Ok(None)
            }
            StmtKind::With { bindings, body } => {
                self.push_scope();
                for b in bindings {
                    if b.is_inout {
                        let (place, static_wb) = self.lower_place_with_static(&b.value)?;
                        if self.cur_bb.is_none() {
                            self.pop_scope();
                            return Ok(None);
                        }
                        let op = Operand::Copy(place.clone());
                        self.push_stmt(MirStmt::PushCap {
                            cap_name: b.cap_name.clone(),
                            value: op,
                            inout_place: Some(place),
                            span: b.span.clone(),
                        });
                        if let Some(scope) = self.scopes.last_mut() {
                            scope.cap_depth += 1;
                            if let Some(wb) = static_wb {
                                scope.cap_static_writebacks.push(wb);
                            }
                        }
                    } else {
                        let op = match self.lower_expr(&b.value, None)? {
                            Some(v) => v,
                            None => {
                                self.pop_scope();
                                return Ok(None);
                            }
                        };
                        self.push_stmt(MirStmt::PushCap {
                            cap_name: b.cap_name.clone(),
                            value: op,
                            inout_place: None,
                            span: b.span.clone(),
                        });
                        if let Some(scope) = self.scopes.last_mut() {
                            scope.cap_depth += 1;
                        }
                    }
                }

                let body_val = self.lower_block(body, is_tail_value, tail_expected)?;
                if self.cur_bb.is_some() {
                    let scope_depth = self.scopes.len() - 1;
                    self.emit_pop_caps_to(scope_depth);
                }
                self.pop_scope();
                Ok(body_val)
            }
            StmtKind::Assign { target, value } => {
                let target_unwrapped = unwrap_parens(target);
                if let ExprKind::Ident(name) = &target_unwrapped.kind {
                    if self.lookup_local(name).is_none()
                        && !self.is_struct_invariant_field(name)
                        && self.lowerer.symbols().statics.contains_key(name)
                    {
                        let static_ty = self
                            .lowerer
                            .symbols()
                            .statics
                            .get(name)
                            .map(|s| default_ty(&s.ty));
                        let val_op = self.lower_expr_moved_if_unique(value, static_ty.as_ref())?;
                        if self.cur_bb.is_some() {
                            self.push_stmt(MirStmt::WriteStatic {
                                name: name.clone(),
                                value: val_op,
                            });
                        }
                        return Ok(None);
                    }
                }

                let lhs_ty = self.expr_ty(target);
                let mut pending_consume = Vec::new();
                let val_op = match self.eval_pending_unique_arg(
                    value,
                    Some(&lhs_ty),
                    true,
                    &mut pending_consume,
                )? {
                    Some(v) => v,
                    None => return Ok(None),
                };
                if self.cur_bb.is_none() {
                    return Ok(None);
                }
                let (place, static_wb) = self.lower_place_with_static(target)?;
                if self.cur_bb.is_none() {
                    return Ok(None);
                }
                self.flush_pending_consume(&pending_consume);
                if place.projections.is_empty() {
                    self.mark_live(place.local);
                }
                self.push_stmt(MirStmt::Assign(place, Rvalue::Use(val_op)));
                if let Some((sname, tmp_local)) = static_wb {
                    self.push_stmt(MirStmt::WriteStatic {
                        name: sname,
                        value: Operand::Copy(Place::local(tmp_local)),
                    });
                }
                Ok(None)
            }
            StmtKind::Expr(e) => {
                if is_tail_value {
                    let val = self.lower_expr_moved_if_unique(e, tail_expected)?;
                    if self.cur_bb.is_none() {
                        return Ok(None);
                    }
                    Ok(Some(val))
                } else {
                    self.lower_expr(e, None)?;
                    Ok(None)
                }
            }
        }
    }

    fn bind_let_pattern(
        &mut self,
        pat: &Pattern,
        val: Operand,
        ty: &Ty,
        is_mut: bool,
    ) -> Result<(), String> {
        match &pat.kind {
            PatternKind::Ident(name) => {
                if name == "_" {
                    let _ = val;
                    return Ok(());
                }
                let concrete_ty = default_ty(ty);
                let is_unique = self.lowerer.is_unique_ty(&concrete_ty);
                let local =
                    self.func
                        .alloc_local(Some(name.clone()), concrete_ty, is_mut, is_unique);
                self.push_stmt(MirStmt::Assign(Place::local(local), Rvalue::Use(val)));
                self.bind_local(name.clone(), local);
                Ok(())
            }
            PatternKind::Tuple(elems) => match elems.len() {
                0 => Ok(()),
                1 => self.bind_let_pattern(&elems[0], val, ty, is_mut),
                _ => {
                    let tuple_tmp = self.alloc_temp_untracked(ty.clone());
                    self.push_stmt(MirStmt::Assign(tuple_tmp.clone(), Rvalue::Use(val)));
                    let elem_tys: Vec<Ty> = match ty {
                        Ty::Tuple(ts) => ts.clone(),
                        _ => vec![Ty::Error; elems.len()],
                    };
                    for (idx, sub) in elems.iter().enumerate() {
                        let sub_ty = elem_tys.get(idx).cloned().unwrap_or(Ty::Error);
                        let elem_tmp = self.alloc_temp_untracked(sub_ty.clone());
                        self.push_stmt(MirStmt::Assign(
                            elem_tmp.clone(),
                            Rvalue::ExtractField {
                                base: Operand::Copy(tuple_tmp.clone()),
                                index: idx,
                            },
                        ));
                        self.bind_let_pattern(sub, Operand::Move(elem_tmp), &sub_ty, is_mut)?;
                    }
                    Ok(())
                }
            },
            _ => Ok(()),
        }
    }

    fn lower_for(
        &mut self,
        is_inout: bool,
        pattern: &Pattern,
        iter: &Expr,
        body: &Block,
    ) -> Result<(), String> {
        let iter_ty = self.expr_ty(iter);
        if let Ty::Range(inner) = &iter_ty {
            let elem_ty = default_ty(inner.as_ref());
            let range_op = self
                .lower_expr(iter, None)?
                .unwrap_or(Operand::Const(MirConst::Unit));
            if self.cur_bb.is_none() {
                return Ok(());
            }
            let range_tmp = self.alloc_temp_untracked(iter_ty.clone());
            self.push_stmt(MirStmt::Assign(range_tmp.clone(), Rvalue::Use(range_op)));

            let idx_local = self.func.alloc_local(None, elem_ty.clone(), true, false);
            let end_local = self.func.alloc_local(None, elem_ty.clone(), false, false);
            self.push_stmt(MirStmt::Assign(
                Place::local(idx_local),
                Rvalue::ExtractField {
                    base: Operand::Copy(range_tmp.clone()),
                    index: 0,
                },
            ));
            self.push_stmt(MirStmt::Assign(
                Place::local(end_local),
                Rvalue::ExtractField {
                    base: Operand::Copy(range_tmp),
                    index: 1,
                },
            ));

            let header_bb = self.func.alloc_block();
            let body_bb = self.func.alloc_block();
            let step_bb = self.func.alloc_block();
            let exit_bb = self.func.alloc_block();

            self.set_terminator(Terminator::Goto(header_bb));
            self.cur_bb = Some(header_bb);
            let cond = self.materialize_rvalue(
                Rvalue::Binary(
                    BinaryOp::Lt,
                    Operand::Copy(Place::local(idx_local)),
                    Operand::Copy(Place::local(end_local)),
                ),
                Ty::Prim(PrimTy::Bool),
            );
            self.set_terminator(Terminator::Branch {
                cond,
                then_bb: body_bb,
                else_bb: exit_bb,
            });

            self.cur_bb = Some(body_bb);
            self.push_scope();
            self.bind_let_pattern(
                pattern,
                Operand::Copy(Place::local(idx_local)),
                &elem_ty,
                false,
            )?;
            self.loop_stack.push(LoopTarget {
                break_bb: exit_bb,
                continue_bb: step_bb,
                scope_depth: self.scopes.len() - 1,
                has_break: false,
                break_live_uniques: Vec::new(),
            });
            let header_live = self.snapshot_live_uniques();
            self.lower_block(body, false, None)?;
            let loop_target = self.loop_stack.pop().expect("loop target pushed");
            self.pop_scope();
            if self.cur_bb.is_some() {
                self.set_terminator(Terminator::Goto(step_bb));
            }

            self.cur_bb = Some(step_bb);
            self.push_stmt(MirStmt::Assign(
                Place::local(idx_local),
                Rvalue::Binary(
                    BinaryOp::Add,
                    Operand::Copy(Place::local(idx_local)),
                    Operand::Const(MirConst::Int(1, elem_ty)),
                ),
            ));
            self.set_terminator(Terminator::Goto(header_bb));
            self.restore_live_uniques(&header_live);
            let mut exits = vec![header_live[..self.scopes.len()].to_vec()];
            exits.extend(loop_target.break_live_uniques);
            self.intersect_live_uniques(self.scopes.len(), &exits);
            self.cur_bb = Some(exit_bb);
            return Ok(());
        }

        // Collection loop: Vec, Slice, MutSlice, StaticSlice, Array
        let elem_ty = match &iter_ty {
            Ty::Array(et, _) => default_ty(et.as_ref()),
            Ty::Named { args, .. } => args.first().map(default_ty).unwrap_or(Ty::Error),
            _ => Ty::Error,
        };

        let mut static_wb: Option<(String, LocalId)> = None;
        let iter_place = if is_inout && self.is_place_expr(iter) {
            let (p, wb) = self.lower_place_with_static(iter)?;
            if self.cur_bb.is_none() {
                return Ok(());
            }
            static_wb = wb;
            p
        } else {
            let iter_op = self
                .lower_expr(iter, None)?
                .unwrap_or(Operand::Const(MirConst::Unit));
            if self.cur_bb.is_none() {
                return Ok(());
            }
            let tmp = self.alloc_temp_untracked(iter_ty.clone());
            self.push_stmt(MirStmt::Assign(tmp.clone(), Rvalue::Use(iter_op)));
            tmp
        };

        let has_static_wb = static_wb.is_some();
        if let Some(wb) = static_wb {
            // Keep `for inout STATIC_MUT` write-back on a loop-level scope so `return` / `fail` / `?`
            // flush `WriteStatic`, while `break` / `continue` skip flushing until `exit_bb`.
            self.push_scope();
            if let Some(scope) = self.scopes.last_mut() {
                scope.cap_static_writebacks.push(wb);
            }
        }

        let usize_ty = Ty::Prim(PrimTy::Usize);
        let len_local = self.func.alloc_local(None, usize_ty.clone(), false, false);
        self.push_stmt(MirStmt::Assign(
            Place::local(len_local),
            Rvalue::Len(Operand::Copy(iter_place.clone())),
        ));
        let idx_local = self.func.alloc_local(None, usize_ty.clone(), true, false);
        self.push_stmt(MirStmt::Assign(
            Place::local(idx_local),
            Rvalue::Use(Operand::Const(MirConst::Int(0, usize_ty.clone()))),
        ));

        let header_bb = self.func.alloc_block();
        let body_bb = self.func.alloc_block();
        let step_bb = self.func.alloc_block();
        let exit_bb = self.func.alloc_block();

        self.set_terminator(Terminator::Goto(header_bb));
        self.cur_bb = Some(header_bb);
        let cond = self.materialize_rvalue(
            Rvalue::Binary(
                BinaryOp::Lt,
                Operand::Copy(Place::local(idx_local)),
                Operand::Copy(Place::local(len_local)),
            ),
            Ty::Prim(PrimTy::Bool),
        );
        self.set_terminator(Terminator::Branch {
            cond,
            then_bb: body_bb,
            else_bb: exit_bb,
        });

        self.cur_bb = Some(body_bb);
        self.push_scope();
        let indexed_place =
            iter_place.with_projection(Projection::Index(Operand::Copy(Place::local(idx_local))));
        if is_inout {
            if let PatternKind::Ident(name) = &pattern.kind {
                if name != "_" {
                    let ref_ty = Ty::Named {
                        name: "MutRef".into(),
                        args: vec![elem_ty.clone()],
                    };
                    let ref_local = self
                        .func
                        .alloc_local(Some(name.clone()), ref_ty, true, false);
                    self.push_stmt(MirStmt::Assign(
                        Place::local(ref_local),
                        Rvalue::PlaceRef {
                            place: indexed_place,
                            is_mut: true,
                        },
                    ));
                    self.bind_local(name.clone(), ref_local);
                    self.auto_deref_locals.insert(ref_local);
                }
            } else {
                self.bind_let_pattern(pattern, Operand::Copy(indexed_place), &elem_ty, true)?;
            }
        } else {
            let elem_tmp = self.alloc_temp_untracked(elem_ty.clone());
            self.push_stmt(MirStmt::Assign(
                elem_tmp.clone(),
                Rvalue::Use(Operand::Copy(indexed_place)),
            ));
            self.bind_let_pattern(pattern, Operand::Move(elem_tmp), &elem_ty, false)?;
        }

        self.loop_stack.push(LoopTarget {
            break_bb: exit_bb,
            continue_bb: step_bb,
            scope_depth: self.scopes.len() - 1,
            has_break: false,
            break_live_uniques: Vec::new(),
        });
        let header_live = self.snapshot_live_uniques();
        self.lower_block(body, false, None)?;
        let loop_target = self.loop_stack.pop().expect("loop target pushed");
        self.pop_scope();
        if self.cur_bb.is_some() {
            self.set_terminator(Terminator::Goto(step_bb));
        }

        self.cur_bb = Some(step_bb);
        self.push_stmt(MirStmt::Assign(
            Place::local(idx_local),
            Rvalue::Binary(
                BinaryOp::Add,
                Operand::Copy(Place::local(idx_local)),
                Operand::Const(MirConst::Int(1, usize_ty)),
            ),
        ));
        self.set_terminator(Terminator::Goto(header_bb));
        self.restore_live_uniques(&header_live);
        let mut exits = vec![header_live[..self.scopes.len()].to_vec()];
        exits.extend(loop_target.break_live_uniques);
        self.intersect_live_uniques(self.scopes.len(), &exits);
        self.cur_bb = Some(exit_bb);
        if has_static_wb {
            let wrapper_depth = self.scopes.len() - 1;
            self.emit_pop_caps_to(wrapper_depth);
            self.pop_scope();
        }
        Ok(())
    }

    fn is_place_expr(&self, expr: &Expr) -> bool {
        match &unwrap_parens(expr).kind {
            ExprKind::Ident(name) => {
                self.lookup_local(name).is_some()
                    || self.is_struct_invariant_field(name)
                    || self.lowerer.symbols().statics.contains_key(name)
            }
            ExprKind::SelfRef => self.lookup_local("self").is_some(),
            ExprKind::Field { base, .. } => self.is_place_expr(base),
            ExprKind::Index { base, .. } => self.is_place_expr(base),
            _ => false,
        }
    }

    fn is_borrowed_place(&self, expr: &Expr) -> bool {
        let mut cur = unwrap_parens(expr);
        loop {
            match &cur.kind {
                ExprKind::Ident(name) => {
                    if let Some(id) = self.lookup_local(name) {
                        return self
                            .func
                            .params
                            .iter()
                            .any(|p| p.local == id && p.mode != ParamMode::Take);
                    }
                    return false;
                }
                ExprKind::SelfRef => {
                    if let Some(id) = self.lookup_local("self") {
                        return self
                            .func
                            .params
                            .iter()
                            .any(|p| p.local == id && p.mode != ParamMode::Take);
                    }
                    return false;
                }
                ExprKind::Field { base, .. } | ExprKind::Index { base, .. } => {
                    cur = unwrap_parens(base);
                }
                _ => return false,
            }
        }
    }

    fn is_struct_invariant_field(&self, name: &str) -> bool {
        self.struct_invariant_fields
            .as_ref()
            .is_some_and(|(_, fields)| fields.contains(name))
    }

    fn lower_place_with_static(
        &mut self,
        expr: &Expr,
    ) -> Result<(Place, Option<(String, LocalId)>), String> {
        let cur = unwrap_parens(expr);
        match &cur.kind {
            ExprKind::SelfRef => {
                let id = self
                    .lookup_local("self")
                    .ok_or_else(|| "unresolved `self` place".to_string())?;
                Ok((self.local_place(id), None))
            }
            ExprKind::Ident(name) => {
                if let Some(id) = self.lookup_local(name) {
                    return Ok((self.local_place(id), None));
                }
                if let Some((self_id, fields)) = &self.struct_invariant_fields {
                    if fields.contains(name) {
                        return Ok((
                            Place::local(*self_id).with_projection(Projection::Field(name.clone())),
                            None,
                        ));
                    }
                }
                if let Some((static_ty, is_mut)) = self
                    .lowerer
                    .symbols()
                    .statics
                    .get(name)
                    .map(|si| (default_ty(&si.ty), si.is_mut))
                {
                    let tmp = self.alloc_temp_untracked(static_ty);
                    self.push_stmt(MirStmt::Assign(
                        tmp.clone(),
                        Rvalue::ReadStatic(name.clone()),
                    ));
                    let wb = if is_mut {
                        Some((name.clone(), tmp.local))
                    } else {
                        None
                    };
                    return Ok((tmp, wb));
                }
                Err(format!("unresolved place identifier `{name}`"))
            }
            ExprKind::Field { base, field } => {
                let base_ty = self.expr_ty(base);
                let (mut place, wb) = if self.is_place_expr(base) {
                    self.lower_place_with_static(base)?
                } else {
                    let op = self
                        .lower_expr(base, None)?
                        .unwrap_or(Operand::Const(MirConst::Unit));
                    let tmp = self.alloc_temp_untracked(base_ty.clone());
                    self.push_stmt(MirStmt::Assign(tmp.clone(), Rvalue::Use(op)));
                    (tmp, None)
                };
                if self.cur_bb.is_none() {
                    return Ok((place, None));
                }
                if is_ref_ty(&base_ty) {
                    place = place.with_projection(Projection::Deref);
                }
                Ok((place.with_projection(Projection::Field(field.clone())), wb))
            }
            ExprKind::Index { base, index } => {
                let base_ty = self.expr_ty(base);
                let (mut place, wb) = if self.is_place_expr(base) {
                    self.lower_place_with_static(base)?
                } else {
                    let op = self
                        .lower_expr(base, None)?
                        .unwrap_or(Operand::Const(MirConst::Unit));
                    let tmp = self.alloc_temp_untracked(base_ty.clone());
                    self.push_stmt(MirStmt::Assign(tmp.clone(), Rvalue::Use(op)));
                    (tmp, None)
                };
                if self.cur_bb.is_none() {
                    return Ok((place, None));
                }
                let idx_op = self
                    .lower_expr(index, Some(&Ty::Prim(PrimTy::Usize)))?
                    .unwrap_or(Operand::Const(MirConst::Int(0, Ty::Prim(PrimTy::Usize))));
                if self.cur_bb.is_none() {
                    return Ok((place, None));
                }
                if is_ref_ty(&base_ty) {
                    place = place.with_projection(Projection::Deref);
                }
                Ok((place.with_projection(Projection::Index(idx_op)), wb))
            }
            _ => {
                let ty = self.expr_ty(cur);
                let op = self
                    .lower_expr(cur, None)?
                    .unwrap_or(Operand::Const(MirConst::Unit));
                let tmp = self.alloc_temp_untracked(ty);
                self.push_stmt(MirStmt::Assign(tmp.clone(), Rvalue::Use(op)));
                Ok((tmp, None))
            }
        }
    }

    fn lower_place(&mut self, expr: &Expr) -> Result<Place, String> {
        let (place, _) = self.lower_place_with_static(expr)?;
        Ok(place)
    }

    fn lower_expr(
        &mut self,
        expr: &Expr,
        expected: Option<&Ty>,
    ) -> Result<Option<Operand>, String> {
        let cur = unwrap_parens(expr);
        match &cur.kind {
            ExprKind::Error => Ok(Some(Operand::Const(MirConst::Unit))),
            ExprKind::Bool(b) => Ok(Some(Operand::Const(MirConst::Bool(*b)))),
            ExprKind::Char(raw) => {
                let c = unescape_char_lit(raw)?;
                Ok(Some(Operand::Const(MirConst::Char(c))))
            }
            ExprKind::Str(raw) => {
                let s = unescape_str_lit(raw);
                Ok(Some(Operand::Const(MirConst::Str(s))))
            }
            ExprKind::Int(raw) => {
                let v = parse_int_lit(raw)?;
                let ty = match expected {
                    Some(t) if matches!(t, Ty::Prim(p) if p.is_int()) => t.clone(),
                    _ => match self.raw_expr_ty(cur) {
                        Some(t @ Ty::Prim(p)) if p.is_int() => t,
                        _ => Ty::Prim(PrimTy::I64),
                    },
                };
                Ok(Some(Operand::Const(MirConst::Int(v, ty))))
            }
            ExprKind::Float(raw) => {
                let v = parse_float_lit(raw)?;
                let ty = match expected {
                    Some(t) if matches!(t, Ty::Prim(p) if p.is_float()) => t.clone(),
                    _ => match self.raw_expr_ty(cur) {
                        Some(t @ Ty::Prim(p)) if p.is_float() => t,
                        _ => Ty::Prim(PrimTy::F64),
                    },
                };
                Ok(Some(Operand::Const(MirConst::Float(v, ty))))
            }
            ExprKind::SelfRef => {
                let id = self
                    .lookup_local("self")
                    .ok_or_else(|| "unresolved `self`".to_string())?;
                let place = self.local_place(id);
                Ok(Some(self.operand_for_place(place, false)))
            }
            ExprKind::Ident(name) => {
                if name == "None" {
                    let opt_ty = expected.cloned().unwrap_or_else(|| self.expr_ty(cur));
                    return Ok(Some(
                        self.materialize_rvalue(Rvalue::WrapOption(None), opt_ty),
                    ));
                }
                if let Some(id) = self.lookup_local(name) {
                    let place = self.local_place(id);
                    return Ok(Some(self.operand_for_place(place, false)));
                }
                if let Some((self_id, fields)) = &self.struct_invariant_fields {
                    if fields.contains(name) {
                        let place =
                            Place::local(*self_id).with_projection(Projection::Field(name.clone()));
                        return Ok(Some(Operand::Copy(place)));
                    }
                }
                if let Some(ci) = self.lowerer.symbols().consts.get(name) {
                    let ty = default_ty(&ci.ty);
                    return Ok(Some(
                        self.materialize_rvalue(Rvalue::ReadConst(name.clone()), ty),
                    ));
                }
                if let Some(si) = self.lowerer.symbols().statics.get(name) {
                    let ty = default_ty(&si.ty);
                    return Ok(Some(
                        self.materialize_rvalue(Rvalue::ReadStatic(name.clone()), ty),
                    ));
                }
                if let Some(ref mname) = self.inline_mod {
                    if let Some(&fn_id) = self.lowerer.mod_fns.get(&(mname.clone(), name.clone())) {
                        return Ok(Some(Operand::Const(MirConst::FnRef(fn_id))));
                    }
                }
                if let Some(fn_id) = self.lowerer.lookup_workspace_fn(&self.current_module, name) {
                    return Ok(Some(Operand::Const(MirConst::FnRef(fn_id))));
                }
                Err(format!("unresolved identifier `{name}` in MIR lowering"))
            }
            ExprKind::Tuple(elems) => {
                if elems.is_empty() {
                    return Ok(Some(Operand::Const(MirConst::Unit)));
                }
                let exp_elems = match expected {
                    Some(Ty::Tuple(ts)) if ts.len() == elems.len() => Some(ts.clone()),
                    _ => None,
                };
                let mut ops = Vec::with_capacity(elems.len());
                let mut pending_consume = Vec::new();
                for (i, e) in elems.iter().enumerate() {
                    let exp = exp_elems.as_ref().and_then(|ts| ts.get(i));
                    let Some(op) =
                        self.eval_pending_unique_arg(e, exp, true, &mut pending_consume)?
                    else {
                        return Ok(None);
                    };
                    ops.push(op);
                }
                self.flush_pending_consume(&pending_consume);
                let ty = self.expr_ty(cur);
                Ok(Some(self.materialize_rvalue(Rvalue::Tuple(ops), ty)))
            }
            ExprKind::Array(elems) => {
                let exp_elem = expected.and_then(collection_elem_ty);
                let mut ops = Vec::with_capacity(elems.len());
                let mut pending_consume = Vec::new();
                for e in elems {
                    let Some(op) = self.eval_pending_unique_arg(
                        e,
                        exp_elem.as_ref(),
                        true,
                        &mut pending_consume,
                    )?
                    else {
                        return Ok(None);
                    };
                    ops.push(op);
                }
                self.flush_pending_consume(&pending_consume);
                let ty = expected.cloned().unwrap_or_else(|| self.expr_ty(cur));
                Ok(Some(self.materialize_rvalue(Rvalue::Array(ops), ty)))
            }
            ExprKind::ArrayRepeat { elem, count } => {
                let exp_elem = expected.and_then(collection_elem_ty);
                let mut pending_consume = Vec::new();
                let elem_op = match self.eval_pending_unique_arg(
                    elem,
                    exp_elem.as_ref(),
                    true,
                    &mut pending_consume,
                )? {
                    Some(v) => v,
                    None => return Ok(None),
                };
                if self.cur_bb.is_none() {
                    return Ok(None);
                }
                let count_op = self
                    .lower_expr(count, Some(&Ty::Prim(PrimTy::Usize)))?
                    .unwrap_or(Operand::Const(MirConst::Int(0, Ty::Prim(PrimTy::Usize))));
                if self.cur_bb.is_none() {
                    return Ok(None);
                }
                self.flush_pending_consume(&pending_consume);
                let ty = expected.cloned().unwrap_or_else(|| self.expr_ty(cur));
                Ok(Some(self.materialize_rvalue(
                    Rvalue::ArrayRepeat {
                        elem: elem_op,
                        count: count_op,
                    },
                    ty,
                )))
            }
            ExprKind::Unary { op, expr: inner } => {
                let inner_op = match self.lower_expr(inner, expected)? {
                    Some(v) => v,
                    None => return Ok(None),
                };
                let ty = expected
                    .filter(|t| matches!(t, Ty::Prim(p) if p.is_numeric() || *p == PrimTy::Bool))
                    .cloned()
                    .unwrap_or_else(|| self.expr_ty(cur));
                Ok(Some(
                    self.materialize_rvalue(Rvalue::Unary(*op, inner_op), ty),
                ))
            }
            ExprKind::Binary { op, lhs, rhs } => self.lower_binary(*op, lhs, rhs, expected, cur),
            ExprKind::Field { base, field } => {
                let base_unwrapped = unwrap_parens(base);
                if let ExprKind::Ident(ename) = &base_unwrapped.kind {
                    if self.lookup_local(ename).is_none() && !self.is_struct_invariant_field(ename)
                    {
                        if ename == "Option" && field == "None" {
                            let opt_ty = expected.cloned().unwrap_or_else(|| self.expr_ty(cur));
                            return Ok(Some(
                                self.materialize_rvalue(Rvalue::WrapOption(None), opt_ty),
                            ));
                        }
                        if let Some(einfo) = self.lowerer.symbols().enums.get(ename) {
                            if einfo.variants.contains_key(field) {
                                let ty = self.expr_ty(cur);
                                return Ok(Some(self.materialize_rvalue(
                                    Rvalue::Enum {
                                        enum_name: ename.clone(),
                                        variant: field.clone(),
                                        fields: Vec::new(),
                                    },
                                    ty,
                                )));
                            }
                        }
                    }
                }
                let place = self.lower_place(cur)?;
                if self.cur_bb.is_none() {
                    return Ok(None);
                }
                Ok(Some(Operand::Copy(place)))
            }
            ExprKind::Index { .. } => {
                let place = self.lower_place(cur)?;
                if self.cur_bb.is_none() {
                    return Ok(None);
                }
                Ok(Some(Operand::Copy(place)))
            }
            ExprKind::Await(inner) => self.lower_expr(inner, expected),
            ExprKind::Try(inner) => self.lower_try(inner, expected, &cur.span),
            ExprKind::Call { callee, args } => self.lower_call(callee, args, expected, cur),
            ExprKind::Closure { params, body } => self.lower_closure(params, body, expected, cur),
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => self.lower_if(cond, then_block, else_branch.as_deref(), expected, cur),
            ExprKind::Match { scrutinee, arms } => self.lower_match(scrutinee, arms, expected, cur),
            ExprKind::Unsafe(b) | ExprKind::Comptime(b) | ExprKind::Block(b) => {
                self.lower_block(b, true, expected)
            }
        }
    }

    /// Lowers an expression, emitting `Operand::Move` (and consuming) if it's a bare `unique` place.
    fn lower_expr_moved_if_unique(
        &mut self,
        expr: &Expr,
        expected: Option<&Ty>,
    ) -> Result<Operand, String> {
        let cur = unwrap_parens(expr);
        match &cur.kind {
            ExprKind::Ident(name) => {
                if let Some(id) = self.lookup_local(name) {
                    let place = self.local_place(id);
                    return Ok(self.operand_for_place(place, true));
                }
            }
            ExprKind::SelfRef => {
                if let Some(id) = self.lookup_local("self") {
                    let place = self.local_place(id);
                    return Ok(self.operand_for_place(place, true));
                }
            }
            _ => {}
        }
        Ok(self
            .lower_expr(cur, expected)?
            .unwrap_or(Operand::Const(MirConst::Unit)))
    }

    fn lower_binary(
        &mut self,
        op: BinaryOp,
        lhs: &Expr,
        rhs: &Expr,
        expected: Option<&Ty>,
        full_expr: &Expr,
    ) -> Result<Option<Operand>, String> {
        match op {
            BinaryOp::And | BinaryOp::Or => {
                let bool_ty = Ty::Prim(PrimTy::Bool);
                let lhs_op = match self.lower_expr(lhs, Some(&bool_ty))? {
                    Some(v) => v,
                    None => return Ok(None),
                };
                let res_local = self.func.alloc_local(None, bool_ty.clone(), true, false);
                let rhs_bb = self.func.alloc_block();
                let short_bb = self.func.alloc_block();
                let join_bb = self.func.alloc_block();

                if op == BinaryOp::And {
                    self.set_terminator(Terminator::Branch {
                        cond: lhs_op,
                        then_bb: rhs_bb,
                        else_bb: short_bb,
                    });
                } else {
                    self.set_terminator(Terminator::Branch {
                        cond: lhs_op,
                        then_bb: short_bb,
                        else_bb: rhs_bb,
                    });
                }

                self.cur_bb = Some(short_bb);
                let short_val = op == BinaryOp::Or;
                self.push_stmt(MirStmt::Assign(
                    Place::local(res_local),
                    Rvalue::Use(Operand::Const(MirConst::Bool(short_val))),
                ));
                self.set_terminator(Terminator::Goto(join_bb));

                self.cur_bb = Some(rhs_bb);
                let rhs_op = self.lower_expr(rhs, Some(&bool_ty))?;
                if self.cur_bb.is_some() {
                    self.push_stmt(MirStmt::Assign(
                        Place::local(res_local),
                        Rvalue::Use(rhs_op.unwrap_or(Operand::Const(MirConst::Bool(false)))),
                    ));
                    self.set_terminator(Terminator::Goto(join_bb));
                }

                self.cur_bb = Some(join_bb);
                Ok(Some(Operand::Copy(Place::local(res_local))))
            }
            BinaryOp::Add
            | BinaryOp::Sub
            | BinaryOp::Mul
            | BinaryOp::Div
            | BinaryOp::Rem
            | BinaryOp::BitOr
            | BinaryOp::BitXor
            | BinaryOp::BitAnd
            | BinaryOp::Shl
            | BinaryOp::Shr => {
                let res_ty = match expected {
                    Some(t) if matches!(t, Ty::Prim(p) if p.is_numeric()) => t.clone(),
                    _ => self.expr_ty(full_expr),
                };
                let lhs_op = match self.lower_expr(lhs, Some(&res_ty))? {
                    Some(v) => v,
                    None => return Ok(None),
                };
                let rhs_op = match self.lower_expr(rhs, Some(&res_ty))? {
                    Some(v) => v,
                    None => return Ok(None),
                };
                Ok(Some(self.materialize_rvalue(
                    Rvalue::Binary(op, lhs_op, rhs_op),
                    res_ty,
                )))
            }
            BinaryOp::Range => {
                let range_ty = self.expr_ty(full_expr);
                let elem_hint = match &range_ty {
                    Ty::Range(inner) => Some(default_ty(inner)),
                    _ => None,
                };
                let lhs_op = match self.lower_expr(lhs, elem_hint.as_ref())? {
                    Some(v) => v,
                    None => return Ok(None),
                };
                let rhs_op = match self.lower_expr(rhs, elem_hint.as_ref())? {
                    Some(v) => v,
                    None => return Ok(None),
                };
                Ok(Some(self.materialize_rvalue(
                    Rvalue::Binary(op, lhs_op, rhs_op),
                    range_ty,
                )))
            }
            BinaryOp::Lt
            | BinaryOp::Le
            | BinaryOp::Gt
            | BinaryOp::Ge
            | BinaryOp::Eq
            | BinaryOp::Ne => {
                let l_raw = self.raw_expr_ty(unwrap_parens(lhs));
                let r_raw = self.raw_expr_ty(unwrap_parens(rhs));
                let l_hint = match (&l_raw, &r_raw) {
                    (Some(Ty::IntVar | Ty::FloatVar) | None, Some(rt))
                        if !matches!(rt, Ty::IntVar | Ty::FloatVar | Ty::StrLit | Ty::Error) =>
                    {
                        Some(default_ty(rt))
                    }
                    _ => None,
                };
                let r_hint = match (&l_raw, &r_raw) {
                    (Some(lt), Some(Ty::IntVar | Ty::FloatVar) | None)
                        if !matches!(lt, Ty::IntVar | Ty::FloatVar | Ty::StrLit | Ty::Error) =>
                    {
                        Some(default_ty(lt))
                    }
                    _ => None,
                };
                let lhs_op = match self.lower_expr(lhs, l_hint.as_ref())? {
                    Some(v) => v,
                    None => return Ok(None),
                };
                let rhs_op = match self.lower_expr(rhs, r_hint.as_ref())? {
                    Some(v) => v,
                    None => return Ok(None),
                };
                Ok(Some(self.materialize_rvalue(
                    Rvalue::Binary(op, lhs_op, rhs_op),
                    Ty::Prim(PrimTy::Bool),
                )))
            }
        }
    }

    fn lower_try(
        &mut self,
        inner: &Expr,
        expected: Option<&Ty>,
        span: &Span,
    ) -> Result<Option<Operand>, String> {
        // Fast path: `call()?` or `call().await?` can unwind directly on Fail without wrapping in Result.
        let inner_call = unwrap_await_and_parens(inner);
        if let ExprKind::Call { callee, args } = &inner_call.kind {
            if self.expr_has_errors(inner_call) {
                return self.lower_call_direct_try(callee, args, expected, inner_call, span);
            }
        }

        // General path: evaluate inner (produces Value::Result), test IsOk, unwind Fail on Err.
        let res_ty = self.expr_ty(inner);
        let res_op = self.lower_expr_moved_if_unique(inner, expected)?;
        if self.cur_bb.is_none() {
            return Ok(None);
        }
        let res_place = self.alloc_temp_untracked(res_ty.clone());
        self.push_stmt(MirStmt::Assign(res_place.clone(), Rvalue::Use(res_op)));
        let is_ok = self.materialize_rvalue(
            Rvalue::MatchTest {
                scrutinee: Operand::Copy(res_place.clone()),
                test: MatchTestKind::IsOk,
            },
            Ty::Prim(PrimTy::Bool),
        );
        let ok_bb = self.func.alloc_block();
        let err_bb = self.func.alloc_block();
        self.set_terminator(Terminator::Branch {
            cond: is_ok,
            then_bb: ok_bb,
            else_bb: err_bb,
        });

        self.cur_bb = Some(err_bb);
        let err_tmp = self.alloc_temp_untracked(Ty::Error);
        self.push_stmt(MirStmt::Assign(
            err_tmp.clone(),
            Rvalue::ExtractField {
                base: Operand::Copy(res_place.clone()),
                index: 0,
            },
        ));
        self.emit_exit_invariant_checks(None, span);
        self.emit_fail_cleanup(span);
        self.set_terminator(Terminator::Fail(Operand::Move(err_tmp)));

        self.cur_bb = Some(ok_bb);
        let ok_tmp = self.alloc_temp_untracked(res_ty);
        self.push_stmt(MirStmt::Assign(
            ok_tmp.clone(),
            Rvalue::ExtractField {
                base: Operand::Move(res_place),
                index: 0,
            },
        ));
        self.track_unique(ok_tmp.local);
        Ok(Some(self.operand_for_place(ok_tmp, true)))
    }

    fn lower_call(
        &mut self,
        callee: &Expr,
        args: &[CallArg],
        expected: Option<&Ty>,
        full_expr: &Expr,
    ) -> Result<Option<Operand>, String> {
        let callee_unwrapped = unwrap_parens(callee);

        // 1. Predeclared special calls & constructors with `Ident` callee
        if let ExprKind::Ident(name) = &callee_unwrapped.kind {
            if self.lookup_local(name).is_none() && !self.is_struct_invariant_field(name) {
                match name.as_str() {
                    "old" if self.old_bag.is_some() => {
                        let inner = args
                            .first()
                            .map(|a| &a.value)
                            .ok_or_else(|| "`old(...)` expects 1 argument".to_string())?;
                        return self.lower_old_capture(inner, expected, &full_expr.span);
                    }
                    "forall" | "exists" => {
                        let range_op = self
                            .lower_expr(&args[0].value, None)?
                            .unwrap_or(Operand::Const(MirConst::Unit));
                        if self.cur_bb.is_none() {
                            return Ok(None);
                        }
                        let pred_op = self
                            .lower_expr(&args[1].value, None)?
                            .unwrap_or(Operand::Const(MirConst::Unit));
                        if self.cur_bb.is_none() {
                            return Ok(None);
                        }
                        let dst = self.alloc_temp_untracked(Ty::Prim(PrimTy::Bool));
                        let next_bb = self.func.alloc_block();
                        self.set_terminator(Terminator::Call {
                            callee: MirCallee::Builtin {
                                target: String::new(),
                                method: name.clone(),
                            },
                            args: vec![
                                MirArg {
                                    operand: range_op,
                                    inout_place: None,
                                },
                                MirArg {
                                    operand: pred_op,
                                    inout_place: None,
                                },
                            ],
                            dst: dst.clone(),
                            next_bb,
                            unwind_fail_bb: None,
                            span: full_expr.span.clone(),
                        });
                        self.cur_bb = Some(next_bb);
                        return Ok(Some(Operand::Copy(dst)));
                    }
                    "size_of" | "align_of" => {
                        let type_name = args
                            .first()
                            .map(|a| type_arg_name(&a.value))
                            .unwrap_or_default();
                        let dst = self.alloc_temp_untracked(Ty::Prim(PrimTy::Usize));
                        let next_bb = self.func.alloc_block();
                        self.set_terminator(Terminator::Call {
                            callee: MirCallee::Builtin {
                                target: String::new(),
                                method: name.clone(),
                            },
                            args: vec![MirArg {
                                operand: Operand::Const(MirConst::Str(type_name)),
                                inout_place: None,
                            }],
                            dst: dst.clone(),
                            next_bb,
                            unwind_fail_bb: None,
                            span: full_expr.span.clone(),
                        });
                        self.cur_bb = Some(next_bb);
                        return Ok(Some(Operand::Copy(dst)));
                    }
                    "Some" => {
                        let exp_inner = match expected {
                            Some(Ty::Named { name, args: targs }) if name == "Option" => {
                                targs.first()
                            }
                            _ => None,
                        };
                        let inner_op =
                            self.lower_expr_moved_if_unique(&args[0].value, exp_inner)?;
                        if self.cur_bb.is_none() {
                            return Ok(None);
                        }
                        let ty = expected.cloned().unwrap_or_else(|| self.expr_ty(full_expr));
                        return Ok(Some(
                            self.materialize_rvalue(Rvalue::WrapOption(Some(inner_op)), ty),
                        ));
                    }
                    "Ok" => {
                        let inner_op = self.lower_expr_moved_if_unique(&args[0].value, expected)?;
                        if self.cur_bb.is_none() {
                            return Ok(None);
                        }
                        let ty = self.expr_ty(full_expr);
                        return Ok(Some(self.materialize_rvalue(
                            Rvalue::WrapResult {
                                is_ok: true,
                                value: inner_op,
                            },
                            ty,
                        )));
                    }
                    "Err" => {
                        let inner_op = self.lower_expr_moved_if_unique(&args[0].value, None)?;
                        if self.cur_bb.is_none() {
                            return Ok(None);
                        }
                        let ty = self.expr_ty(full_expr);
                        return Ok(Some(self.materialize_rvalue(
                            Rvalue::WrapResult {
                                is_ok: false,
                                value: inner_op,
                            },
                            ty,
                        )));
                    }
                    _ => {}
                }

                // Struct constructor
                if let Some(sinfo) = self.lowerer.symbols().structs.get(name).cloned() {
                    let mut evaluated: Vec<(String, Operand)> = Vec::with_capacity(args.len());
                    let mut pending_consume = Vec::new();
                    for (i, arg) in args.iter().enumerate() {
                        let finfo = if let Some(ref fname) = arg.name {
                            sinfo.fields.iter().find(|f| &f.name == fname)
                        } else {
                            sinfo.fields.get(i)
                        };
                        let fty = finfo.map(|f| default_ty(&f.ty));
                        let fname = finfo
                            .map(|f| f.name.clone())
                            .or_else(|| arg.name.clone())
                            .unwrap_or_else(|| format!("field_{i}"));
                        let Some(op) = self.eval_pending_unique_arg(
                            &arg.value,
                            fty.as_ref(),
                            true,
                            &mut pending_consume,
                        )?
                        else {
                            return Ok(None);
                        };
                        evaluated.push((fname, op));
                    }
                    self.flush_pending_consume(&pending_consume);
                    // Reorder into canonical struct field order.
                    let mut ordered = Vec::with_capacity(sinfo.fields.len());
                    for sf in &sinfo.fields {
                        if let Some(pos) = evaluated.iter().position(|(n, _)| n == &sf.name) {
                            ordered.push(evaluated.remove(pos));
                        }
                    }
                    ordered.extend(evaluated);
                    let struct_ty = expected.cloned().unwrap_or_else(|| self.expr_ty(full_expr));
                    let dst = self.alloc_temp_untracked(struct_ty);
                    self.push_stmt(MirStmt::Assign(
                        dst.clone(),
                        Rvalue::Struct {
                            type_name: name.clone(),
                            fields: ordered,
                        },
                    ));
                    self.track_unique(dst.local);
                    if self
                        .lowerer
                        .program
                        .structs
                        .get(name)
                        .is_some_and(|sd| !sd.invariants.is_empty())
                    {
                        self.push_stmt(MirStmt::InvariantCheck {
                            type_name: name.clone(),
                            value: Operand::Copy(dst.clone()),
                            is_ctor: true,
                            span: full_expr.span.clone(),
                        });
                    }
                    return Ok(Some(self.operand_for_place(dst, true)));
                }
            }
        }

        // Qualified `Option.Some(v)` and Enum tuple variant constructor: `Enum.Variant(args...)`
        if let ExprKind::Field { base, field } = &callee_unwrapped.kind {
            if let ExprKind::Ident(ename) = &unwrap_parens(base).kind {
                if self.lookup_local(ename).is_none() && !self.is_struct_invariant_field(ename) {
                    if ename == "Option" && field == "Some" {
                        let exp_inner = match expected {
                            Some(Ty::Named { name, args: targs }) if name == "Option" => {
                                targs.first()
                            }
                            _ => None,
                        };
                        let inner_op =
                            self.lower_expr_moved_if_unique(&args[0].value, exp_inner)?;
                        if self.cur_bb.is_none() {
                            return Ok(None);
                        }
                        let ty = expected.cloned().unwrap_or_else(|| self.expr_ty(full_expr));
                        return Ok(Some(
                            self.materialize_rvalue(Rvalue::WrapOption(Some(inner_op)), ty),
                        ));
                    }
                    if let Some(einfo) = self.lowerer.symbols().enums.get(ename).cloned() {
                        if let Some(payload_tys) = einfo.variants.get(field) {
                            let mut ops = Vec::with_capacity(args.len());
                            let mut pending_consume = Vec::new();
                            for (i, arg) in args.iter().enumerate() {
                                let pty = payload_tys.get(i).map(default_ty);
                                let Some(op) = self.eval_pending_unique_arg(
                                    &arg.value,
                                    pty.as_ref(),
                                    true,
                                    &mut pending_consume,
                                )?
                                else {
                                    return Ok(None);
                                };
                                ops.push(op);
                            }
                            self.flush_pending_consume(&pending_consume);
                            let ty = expected.cloned().unwrap_or_else(|| self.expr_ty(full_expr));
                            return Ok(Some(self.materialize_rvalue(
                                Rvalue::Enum {
                                    enum_name: ename.clone(),
                                    variant: field.clone(),
                                    fields: ops,
                                },
                                ty,
                            )));
                        }
                    }
                }
            }
        }

        // 2. General call (Fn, CapOp, Builtin, Indirect)
        let (mir_callee, mir_args, static_wbs) =
            self.resolve_call_target_and_args(callee_unwrapped, args)?;
        if self.cur_bb.is_none() {
            return Ok(None);
        }
        let ret_ty = expected.cloned().unwrap_or_else(|| self.expr_ty(full_expr));
        let is_fallible = self.expr_has_errors(full_expr);

        if is_fallible {
            let call_dst = self.alloc_temp_untracked(ret_ty.clone());
            let ok_bb = self.func.alloc_block();
            let err_bb = self.func.alloc_block();
            let join_bb = self.func.alloc_block();
            let result_dst = self.alloc_temp_untracked(ret_ty);

            self.set_terminator(Terminator::Call {
                callee: mir_callee,
                args: mir_args,
                dst: call_dst.clone(),
                next_bb: ok_bb,
                unwind_fail_bb: Some(err_bb),
                span: full_expr.span.clone(),
            });

            self.cur_bb = Some(ok_bb);
            self.emit_static_writebacks(&static_wbs);
            self.push_stmt(MirStmt::Assign(
                result_dst.clone(),
                Rvalue::WrapResult {
                    is_ok: true,
                    value: Operand::Move(call_dst.clone()),
                },
            ));
            self.set_terminator(Terminator::Goto(join_bb));

            self.cur_bb = Some(err_bb);
            self.emit_static_writebacks(&static_wbs);
            self.push_stmt(MirStmt::Assign(
                result_dst.clone(),
                Rvalue::WrapResult {
                    is_ok: false,
                    value: Operand::Move(call_dst),
                },
            ));
            self.set_terminator(Terminator::Goto(join_bb));

            self.cur_bb = Some(join_bb);
            self.track_unique(result_dst.local);
            Ok(Some(self.operand_for_place(result_dst, true)))
        } else {
            let dst = self.alloc_temp_untracked(ret_ty);
            let next_bb = self.func.alloc_block();
            self.set_terminator(Terminator::Call {
                callee: mir_callee,
                args: mir_args,
                dst: dst.clone(),
                next_bb,
                unwind_fail_bb: None,
                span: full_expr.span.clone(),
            });
            self.cur_bb = Some(next_bb);
            self.emit_static_writebacks(&static_wbs);
            self.track_unique(dst.local);
            Ok(Some(self.operand_for_place(dst, true)))
        }
    }

    fn emit_static_writebacks(&mut self, writebacks: &[(String, LocalId)]) {
        for (sname, tmp_local) in writebacks {
            self.push_stmt(MirStmt::WriteStatic {
                name: sname.clone(),
                value: Operand::Copy(Place::local(*tmp_local)),
            });
        }
    }

    fn lower_call_direct_try(
        &mut self,
        callee: &Expr,
        args: &[CallArg],
        expected: Option<&Ty>,
        call_expr: &Expr,
        try_span: &Span,
    ) -> Result<Option<Operand>, String> {
        let callee_unwrapped = unwrap_parens(callee);
        let (mir_callee, mir_args, static_wbs) =
            self.resolve_call_target_and_args(callee_unwrapped, args)?;
        if self.cur_bb.is_none() {
            return Ok(None);
        }
        let ok_ty = expected.cloned().unwrap_or_else(|| self.expr_ty(call_expr));
        let dst = self.alloc_temp_untracked(ok_ty);
        let ok_bb = self.func.alloc_block();
        let fail_bb = self.func.alloc_block();

        self.set_terminator(Terminator::Call {
            callee: mir_callee,
            args: mir_args,
            dst: dst.clone(),
            next_bb: ok_bb,
            unwind_fail_bb: Some(fail_bb),
            span: call_expr.span.clone(),
        });

        self.cur_bb = Some(fail_bb);
        self.emit_static_writebacks(&static_wbs);
        self.emit_exit_invariant_checks(None, try_span);
        self.emit_fail_cleanup(try_span);
        self.set_terminator(Terminator::Fail(Operand::Move(dst.clone())));

        self.cur_bb = Some(ok_bb);
        self.emit_static_writebacks(&static_wbs);
        self.track_unique(dst.local);
        Ok(Some(self.operand_for_place(dst, true)))
    }

    fn resolve_call_target_and_args(
        &mut self,
        callee: &Expr,
        args: &[CallArg],
    ) -> Result<ResolvedCall, String> {
        // Case A: `Ident(name)`
        if let ExprKind::Ident(name) = &callee.kind {
            if self.lookup_local(name).is_none() && !self.is_struct_invariant_field(name) {
                if let Some(mname) = self.inline_mod.clone() {
                    if let Some(finfo) = self
                        .lowerer
                        .symbols()
                        .mod_fns
                        .get(&(mname.clone(), name.clone()))
                        .cloned()
                    {
                        let (mir_args, wbs) =
                            self.lower_call_args_reordered(&finfo.params, None, args)?;
                        let fn_id = self
                            .lowerer
                            .mod_fns
                            .get(&(mname.clone(), name.clone()))
                            .copied()
                            .ok_or_else(|| format!("missing mod fn `{mname}.{name}`"))?;
                        return Ok((MirCallee::Fn(fn_id), mir_args, wbs));
                    }
                }
                if let Some(finfo) = self
                    .lowerer
                    .symbols()
                    .lookup_fn(&self.current_module, name)
                    .cloned()
                {
                    let (mir_args, wbs) =
                        self.lower_call_args_reordered(&finfo.params, None, args)?;
                    let mir_callee = if finfo.is_extern {
                        MirCallee::Builtin {
                            target: "extern".to_string(),
                            method: finfo.name.clone(),
                        }
                    } else if is_prelude(&finfo.module_id) {
                        MirCallee::Builtin {
                            target: String::new(),
                            method: finfo.name.clone(),
                        }
                    } else {
                        let fn_id = self
                            .lowerer
                            .lookup_workspace_fn(&self.current_module, name)
                            .ok_or_else(|| format!("missing workspace fn `{name}`"))?;
                        MirCallee::Fn(fn_id)
                    };
                    return Ok((mir_callee, mir_args, wbs));
                }
            }
        }

        // Case B: `Base.member(args)`
        if let ExprKind::Field { base, field } = &callee.kind {
            let base_unwrapped = unwrap_parens(base);
            if let ExprKind::Ident(head) = &base_unwrapped.kind {
                if self.lookup_local(head).is_none() && !self.is_struct_invariant_field(head) {
                    // Module function: `ui.vstack(...)` or `helpers.double(...)`
                    if let Some(finfo) = self
                        .lowerer
                        .symbols()
                        .mod_fns
                        .get(&(head.clone(), field.clone()))
                        .cloned()
                    {
                        let (mir_args, wbs) =
                            self.lower_call_args_reordered(&finfo.params, None, args)?;
                        let mir_callee = if is_prelude(&finfo.module_id) {
                            MirCallee::Builtin {
                                target: head.clone(),
                                method: field.clone(),
                            }
                        } else {
                            let fn_id = self
                                .lowerer
                                .mod_fns
                                .get(&(head.clone(), field.clone()))
                                .copied()
                                .ok_or_else(|| format!("missing mod fn `{head}.{field}`"))?;
                            MirCallee::Fn(fn_id)
                        };
                        return Ok((mir_callee, mir_args, wbs));
                    }

                    // Capability operation: `Clock.now()`, `Ui.read(...)`, `Db.find_user(...)`
                    if let Some(op_info) =
                        self.lowerer.symbols().lookup_cap_op(head, field).cloned()
                    {
                        let (mir_args, wbs) =
                            self.lower_call_args_reordered(&op_info.params, None, args)?;
                        return Ok((
                            MirCallee::CapOp {
                                cap_name: head.clone(),
                                op_name: field.clone(),
                            },
                            mir_args,
                            wbs,
                        ));
                    }

                    // Associated method on type: `Vec.new()`, `Lexer.new(...)`, `u64.from_u32(...)`
                    if let Some(minfo) = self.lowerer.symbols().lookup_method(head, field).cloned()
                    {
                        let (mir_args, wbs) =
                            self.lower_call_args_reordered(&minfo.params, None, args)?;
                        let mir_callee = if is_prelude(&minfo.module_id) {
                            MirCallee::Builtin {
                                target: head.clone(),
                                method: field.clone(),
                            }
                        } else {
                            let fn_id = self
                                .lowerer
                                .lookup_workspace_method(head, field)
                                .ok_or_else(|| format!("missing method `{head}.{field}`"))?;
                            MirCallee::Fn(fn_id)
                        };
                        return Ok((mir_callee, mir_args, wbs));
                    }

                    // Fallback for `task.scope(...)` in prelude-less unit tests (prelude defines `mod task { pub fn scope(...) }`)
                    if head == "task" && field == "scope" {
                        let (mir_args, wbs) = self.lower_raw_args(args)?;
                        return Ok((
                            MirCallee::Builtin {
                                target: "task".to_string(),
                                method: "scope".to_string(),
                            },
                            mir_args,
                            wbs,
                        ));
                    }
                }
            }

            // Instance method call: `recv.method(args)`
            let recv_ty = self.expr_ty(base);
            let unwrapped_recv = unwrap_ref_ty(&recv_ty);
            let recv_head = match &unwrapped_recv {
                Ty::Prim(PrimTy::StaticStr) | Ty::StrLit => Some("str".to_string()),
                Ty::IntVar => Some("i64".to_string()),
                Ty::FloatVar => Some("f64".to_string()),
                other => type_head_name(other),
            };
            if let Some(rname) = recv_head {
                if let Some(minfo) = self.lowerer.symbols().lookup_method(&rname, field).cloned() {
                    let self_mode = minfo
                        .params
                        .first()
                        .filter(|p| p.is_self)
                        .map(|p| p.mode)
                        .unwrap_or(ParamMode::Borrow);
                    let mut pending_consume = Vec::new();
                    let mut wbs = Vec::new();
                    let Some(recv_arg) = self.lower_receiver_arg(
                        base,
                        &recv_ty,
                        self_mode,
                        &mut pending_consume,
                        &mut wbs,
                    )?
                    else {
                        return Ok((
                            MirCallee::Builtin {
                                target: String::new(),
                                method: String::new(),
                            },
                            Vec::new(),
                            Vec::new(),
                        ));
                    };
                    let (mir_args, arg_wbs) = self.lower_call_args_reordered_with_pending(
                        &minfo.params,
                        Some(recv_arg),
                        args,
                        &mut pending_consume,
                    )?;
                    wbs.extend(arg_wbs);
                    if self.cur_bb.is_some() {
                        self.flush_pending_consume(&pending_consume);
                    }
                    let mir_callee = if is_prelude(&minfo.module_id) {
                        MirCallee::Builtin {
                            target: rname,
                            method: field.clone(),
                        }
                    } else {
                        let fn_id = self
                            .lowerer
                            .lookup_workspace_method(&rname, field)
                            .ok_or_else(|| format!("missing method `{rname}.{field}`"))?;
                        MirCallee::Fn(fn_id)
                    };
                    return Ok((mir_callee, mir_args, wbs));
                }
            }
        }

        // Case C: Indirect call (local fn / closure / field of fn type)
        let callee_ty = self.expr_ty(callee);
        let callee_op = self
            .lower_expr(callee, None)?
            .unwrap_or(Operand::Const(MirConst::Unit));
        if self.cur_bb.is_none() {
            return Ok((MirCallee::Indirect(callee_op), Vec::new(), Vec::new()));
        }
        let mut pending_consume = Vec::new();
        let mut wbs = Vec::new();
        let mir_args = if let Ty::Fn { params, .. } = callee_ty {
            let mut out = Vec::with_capacity(args.len());
            for (i, arg) in args.iter().enumerate() {
                let (mode, pty) = params
                    .get(i)
                    .cloned()
                    .unwrap_or((ParamMode::Borrow, Ty::Error));
                let Some(lowered) =
                    self.lower_single_arg(arg, mode, Some(&pty), &mut pending_consume, &mut wbs)?
                else {
                    return Ok((MirCallee::Indirect(callee_op), Vec::new(), Vec::new()));
                };
                out.push(lowered);
            }
            self.flush_pending_consume(&pending_consume);
            out
        } else {
            let (raw_args, raw_wbs) = self.lower_raw_args(args)?;
            wbs.extend(raw_wbs);
            raw_args
        };
        Ok((MirCallee::Indirect(callee_op), mir_args, wbs))
    }

    fn lower_receiver_arg(
        &mut self,
        base: &Expr,
        recv_ty: &Ty,
        mode: ParamMode,
        pending_consume: &mut Vec<LocalId>,
        static_wbs: &mut Vec<(String, LocalId)>,
    ) -> Result<Option<MirArg>, String> {
        let needs_deref = is_ref_ty(recv_ty);
        match mode {
            ParamMode::Inout => {
                let (mut place, wb) = self.lower_place_with_static(base)?;
                if self.cur_bb.is_none() {
                    return Ok(None);
                }
                if let Some(wb_entry) = wb {
                    static_wbs.push(wb_entry);
                }
                if needs_deref {
                    place = place.with_projection(Projection::Deref);
                }
                Ok(Some(MirArg {
                    operand: Operand::Copy(place.clone()),
                    inout_place: Some(place),
                }))
            }
            ParamMode::Take => {
                let op = if needs_deref {
                    let place = self.lower_place(base)?.with_projection(Projection::Deref);
                    if self.cur_bb.is_none() {
                        return Ok(None);
                    }
                    Operand::Move(place)
                } else {
                    match self.eval_pending_unique_arg(base, None, true, pending_consume)? {
                        Some(v) => v,
                        None => return Ok(None),
                    }
                };
                Ok(Some(MirArg {
                    operand: op,
                    inout_place: None,
                }))
            }
            ParamMode::Borrow => {
                let op = if needs_deref {
                    let place = self.lower_place(base)?.with_projection(Projection::Deref);
                    if self.cur_bb.is_none() {
                        return Ok(None);
                    }
                    Operand::Copy(place)
                } else {
                    match self.lower_expr(base, None)? {
                        Some(v) => v,
                        None => return Ok(None),
                    }
                };
                Ok(Some(MirArg {
                    operand: op,
                    inout_place: None,
                }))
            }
        }
    }

    fn lower_call_args_reordered(
        &mut self,
        params: &[ParamInfo],
        recv_arg: Option<MirArg>,
        args: &[CallArg],
    ) -> Result<LoweredArgs, String> {
        let mut pending_consume = Vec::new();
        let res = self.lower_call_args_reordered_with_pending(
            params,
            recv_arg,
            args,
            &mut pending_consume,
        )?;
        if self.cur_bb.is_some() {
            self.flush_pending_consume(&pending_consume);
        }
        Ok(res)
    }

    fn lower_call_args_reordered_with_pending(
        &mut self,
        params: &[ParamInfo],
        recv_arg: Option<MirArg>,
        args: &[CallArg],
        pending_consume: &mut Vec<LocalId>,
    ) -> Result<LoweredArgs, String> {
        let non_self: Vec<&ParamInfo> = params.iter().filter(|p| !p.is_self).collect();
        let mut slotted: Vec<Option<MirArg>> = vec![None; non_self.len()];
        let mut extra: Vec<MirArg> = Vec::new();
        let mut static_wbs: Vec<(String, LocalId)> = Vec::new();

        // Evaluate arguments left-to-right in source order, then place in parameter order.
        for (i, arg) in args.iter().enumerate() {
            let idx = if let Some(ref aname) = arg.name {
                non_self
                    .iter()
                    .position(|p| p.name.as_deref() == Some(aname.as_str()))
            } else if i < non_self.len() {
                Some(i)
            } else {
                None
            };
            let (mode, pty) = idx
                .map(|ix| {
                    let raw_ty = default_ty(&non_self[ix].ty);
                    let exp_ty = if matches!(raw_ty, Ty::Fn { .. }) || !contains_type_param(&raw_ty)
                    {
                        Some(raw_ty)
                    } else {
                        None
                    };
                    (non_self[ix].mode, exp_ty)
                })
                .unwrap_or((
                    if arg.is_inout {
                        ParamMode::Inout
                    } else {
                        ParamMode::Borrow
                    },
                    None,
                ));
            let Some(lowered) =
                self.lower_single_arg(arg, mode, pty.as_ref(), pending_consume, &mut static_wbs)?
            else {
                return Ok((Vec::new(), Vec::new()));
            };
            if let Some(ix) = idx {
                slotted[ix] = Some(lowered);
            } else {
                extra.push(lowered);
            }
        }

        let mut out = Vec::with_capacity(recv_arg.is_some() as usize + non_self.len());
        if let Some(r) = recv_arg {
            out.push(r);
        }
        for item in slotted.into_iter().flatten() {
            out.push(item);
        }
        out.extend(extra);
        Ok((out, static_wbs))
    }

    fn lower_raw_args(&mut self, args: &[CallArg]) -> Result<LoweredArgs, String> {
        let mut out = Vec::with_capacity(args.len());
        let mut pending_consume = Vec::new();
        let mut static_wbs = Vec::new();
        for arg in args {
            let mode = if arg.is_inout {
                ParamMode::Inout
            } else {
                ParamMode::Borrow
            };
            let Some(lowered) =
                self.lower_single_arg(arg, mode, None, &mut pending_consume, &mut static_wbs)?
            else {
                return Ok((Vec::new(), Vec::new()));
            };
            out.push(lowered);
        }
        self.flush_pending_consume(&pending_consume);
        Ok((out, static_wbs))
    }

    fn lower_single_arg(
        &mut self,
        arg: &CallArg,
        mode: ParamMode,
        expected: Option<&Ty>,
        pending_consume: &mut Vec<LocalId>,
        static_wbs: &mut Vec<(String, LocalId)>,
    ) -> Result<Option<MirArg>, String> {
        if arg.is_inout || mode == ParamMode::Inout {
            let (place, wb) = self.lower_place_with_static(&arg.value)?;
            if self.cur_bb.is_none() {
                return Ok(None);
            }
            if let Some(wb_entry) = wb {
                static_wbs.push(wb_entry);
            }
            Ok(Some(MirArg {
                operand: Operand::Copy(place.clone()),
                inout_place: Some(place),
            }))
        } else if mode == ParamMode::Take {
            let Some(op) =
                self.eval_pending_unique_arg(&arg.value, expected, true, pending_consume)?
            else {
                return Ok(None);
            };
            Ok(Some(MirArg {
                operand: op,
                inout_place: None,
            }))
        } else {
            let Some(op) = self.lower_expr(&arg.value, expected)? else {
                return Ok(None);
            };
            Ok(Some(MirArg {
                operand: op,
                inout_place: None,
            }))
        }
    }

    fn lower_old_capture(
        &mut self,
        inner: &Expr,
        expected: Option<&Ty>,
        span: &Span,
    ) -> Result<Option<Operand>, String> {
        let key = canonical_expr_key(inner);
        let existing = self.old_bag.as_ref().and_then(|b| b.map.get(&key).cloned());
        if let Some(slot_name) = existing {
            let ty = expected.cloned().unwrap_or_else(|| self.expr_ty(inner));
            return Ok(Some(
                self.materialize_rvalue(Rvalue::ReadOld(slot_name), ty),
            ));
        }

        let bag = self
            .old_bag
            .take()
            .ok_or_else(|| "`old(...)` outside postcondition".to_string())?;
        let idx = bag.captures.len();
        let slot_name = format!("old_{idx}_{}", expr_label(inner));
        let inner_ty = expected
            .filter(|t| !matches!(t, Ty::Error | Ty::TypeParam(_)))
            .cloned()
            .unwrap_or_else(|| self.expr_ty(inner));
        let eval_fn_name = format!("{}::__old_{idx}", bag.base_name);
        let mut eval_fn = MirFn::new(
            eval_fn_name.clone(),
            &bag.module_id,
            inner_ty.clone(),
            inner.span.clone(),
        );
        for p in &bag.enclosing_params {
            let local = eval_fn.alloc_local(Some(p.name.clone()), p.ty.clone(), false, false);
            eval_fn.params.push(MirParam {
                local,
                name: p.name.clone(),
                mode: ParamMode::Borrow,
                ty: p.ty.clone(),
            });
        }

        let mut fl = FnLowerer::new(
            self.lowerer,
            eval_fn,
            bag.module_id.clone(),
            bag.inline_mod.clone(),
            eval_fn_name,
            bag.type_params.clone(),
        );
        fl.seed_params_scope();
        let val = fl.lower_expr(inner, Some(&inner_ty))?;
        if let Some(bb) = fl.cur_bb {
            let ret_op = val.unwrap_or(Operand::Const(MirConst::Unit));
            fl.func.set_terminator(bb, Terminator::Return(ret_op));
        }
        let finished = fl.func;
        let eval_fn_id = self.lowerer.program.alloc_fn(finished);

        let mut bag = bag;
        bag.map.insert(key, slot_name.clone());
        bag.captures.push(MirOldCapture {
            slot_name: slot_name.clone(),
            eval_fn: eval_fn_id,
            span: span.clone(),
        });
        self.old_bag = Some(bag);

        Ok(Some(
            self.materialize_rvalue(Rvalue::ReadOld(slot_name), inner_ty),
        ))
    }

    fn emit_loop_break(&mut self) -> Result<(), String> {
        let mut target = self
            .loop_stack
            .pop()
            .ok_or_else(|| "`break` outside loop".to_string())?;
        let snap = self.snapshot_live_uniques()[..target.scope_depth].to_vec();
        target.has_break = true;
        target.break_live_uniques.push(snap);
        let break_bb = target.break_bb;
        let scope_depth = target.scope_depth;
        self.loop_stack.push(target);
        self.emit_pop_caps_to(scope_depth);
        self.set_terminator(Terminator::Goto(break_bb));
        Ok(())
    }

    fn emit_loop_continue(&mut self) -> Result<(), String> {
        let target = self
            .loop_stack
            .last()
            .cloned()
            .ok_or_else(|| "`continue` outside loop".to_string())?;
        self.emit_pop_caps_to(target.scope_depth);
        self.set_terminator(Terminator::Goto(target.continue_bb));
        Ok(())
    }

    fn lower_closure(
        &mut self,
        params: &[faro_syntax::ast::ClosureParam],
        body: &Expr,
        expected: Option<&Ty>,
        full_expr: &Expr,
    ) -> Result<Option<Operand>, String> {
        let typed_fn = self.raw_expr_ty(full_expr).map(|t| default_ty(&t));
        let fn_ty = match (&typed_fn, expected) {
            (Some(t @ Ty::Fn { .. }), _) => t.clone(),
            (_, Some(t @ Ty::Fn { .. })) => default_ty(t),
            _ => self.expr_ty(full_expr),
        };
        let exp_modes: Vec<ParamMode> = match expected {
            Some(Ty::Fn { params: eps, .. }) => eps.iter().map(|(m, _)| *m).collect(),
            _ => Vec::new(),
        };
        let (param_tys, ret_ty, is_fallible) = match &fn_ty {
            Ty::Fn {
                params: ps, ret, ..
            } => (
                ps.iter()
                    .enumerate()
                    .map(|(i, (m, t))| {
                        let mode = exp_modes.get(i).copied().unwrap_or(*m);
                        (mode, default_ty(t))
                    })
                    .collect::<Vec<_>>(),
                default_ty(&ret.ty),
                !ret.errors.is_empty(),
            ),
            _ => (
                vec![(ParamMode::Borrow, Ty::Prim(PrimTy::I64)); params.len()],
                self.expr_ty(body),
                false,
            ),
        };

        // Collect free variables in deterministic sorted order (`BTreeSet`), including `self` if captured.
        let mut bound_stack: Vec<HashSet<String>> =
            vec![params.iter().map(|p| p.name.clone()).collect()];
        let mut free_vars = BTreeSet::new();
        self.collect_free_vars(body, &mut bound_stack, &mut free_vars);

        let mut mutated_vars = HashSet::new();
        let mut consumed_vars = HashSet::new();
        let tail_is_unique = self.lowerer.is_unique_ty(&ret_ty);
        self.collect_closure_capture_usage(
            body,
            &mut bound_stack,
            tail_is_unique,
            &mut mutated_vars,
            &mut consumed_vars,
        );

        let closure_idx = self.lowerer.closure_counter;
        self.lowerer.closure_counter += 1;
        let closure_name = format!("{}::__closure#{closure_idx}", self.fn_label);
        let mut closure_fn = MirFn::new(
            closure_name.clone(),
            &self.current_module,
            ret_ty.clone(),
            full_expr.span.clone(),
        );
        closure_fn.is_closure = true;
        closure_fn.is_fallible = is_fallible;

        let mut capture_args: Vec<(String, Operand)> = Vec::new();
        let mut inner_auto_deref: Vec<LocalId> = Vec::new();
        let mut captured_self_local: Option<LocalId> = None;

        for cap_name in &free_vars {
            let outer_local = if cap_name == "self" {
                self.lookup_local("self")
                    .ok_or_else(|| "missing `self` capture".to_string())?
            } else {
                self.lookup_local(cap_name)
                    .ok_or_else(|| format!("missing capture `{cap_name}`"))?
            };
            let outer_is_auto_deref = self.auto_deref_locals.contains(&outer_local);
            let raw_cap_ty = self.func.locals[outer_local.0].ty.clone();
            let logical_ty = if outer_is_auto_deref {
                unwrap_ref_ty(&raw_cap_ty)
            } else {
                raw_cap_ty.clone()
            };

            let is_mutated = mutated_vars.contains(cap_name);
            if is_mutated {
                let mutref_ty = Ty::Named {
                    name: "MutRef".into(),
                    args: vec![logical_ty],
                };
                let inner_local =
                    closure_fn.alloc_local(Some(cap_name.clone()), mutref_ty.clone(), true, false);
                closure_fn.params.push(MirParam {
                    local: inner_local,
                    name: cap_name.clone(),
                    mode: ParamMode::Borrow,
                    ty: mutref_ty.clone(),
                });
                inner_auto_deref.push(inner_local);
                if cap_name == "self" {
                    captured_self_local = Some(inner_local);
                }
                let op = if outer_is_auto_deref {
                    Operand::Copy(Place::local(outer_local))
                } else {
                    let ref_tmp = self.alloc_temp_untracked(mutref_ty);
                    self.push_stmt(MirStmt::Assign(
                        ref_tmp.clone(),
                        Rvalue::PlaceRef {
                            place: Place::local(outer_local),
                            is_mut: true,
                        },
                    ));
                    Operand::Copy(ref_tmp)
                };
                capture_args.push((cap_name.clone(), op));
            } else {
                let outer_is_unique = self.func.locals[outer_local.0].is_unique;
                let consumes_cap = outer_is_unique && consumed_vars.contains(cap_name);
                let cap_mode = if consumes_cap {
                    ParamMode::Take
                } else {
                    ParamMode::Borrow
                };
                let inner_local = closure_fn.alloc_local(
                    Some(cap_name.clone()),
                    logical_ty.clone(),
                    false,
                    consumes_cap,
                );
                closure_fn.params.push(MirParam {
                    local: inner_local,
                    name: cap_name.clone(),
                    mode: cap_mode,
                    ty: logical_ty,
                });
                if cap_name == "self" {
                    captured_self_local = Some(inner_local);
                }
                let outer_place = self.local_place(outer_local);
                let op = self.operand_for_place(outer_place, consumes_cap);
                capture_args.push((cap_name.clone(), op));
            }
        }

        for (i, cp) in params.iter().enumerate() {
            let (mode, pty) = param_tys
                .get(i)
                .cloned()
                .unwrap_or((ParamMode::Borrow, Ty::Error));
            let mode = if cp.is_inout { ParamMode::Inout } else { mode };
            let is_unique = mode == ParamMode::Take && self.lowerer.is_unique_ty(&pty);
            let local = closure_fn.alloc_local(
                Some(cp.name.clone()),
                pty.clone(),
                mode == ParamMode::Inout,
                is_unique,
            );
            closure_fn.params.push(MirParam {
                local,
                name: cp.name.clone(),
                mode,
                ty: pty,
            });
        }

        let carried_old_bag = self.old_bag.take();
        let carried_inv_fields = match (&self.struct_invariant_fields, captured_self_local) {
            (Some((_, fields)), Some(self_id)) => Some((self_id, fields.clone())),
            _ => None,
        };
        let mut fl = FnLowerer::new(
            self.lowerer,
            closure_fn,
            self.current_module.clone(),
            self.inline_mod.clone(),
            closure_name,
            self.type_params.clone(),
        );
        fl.old_bag = carried_old_bag;
        fl.struct_invariant_fields = carried_inv_fields;
        for id in inner_auto_deref {
            fl.auto_deref_locals.insert(id);
        }
        fl.seed_params_scope();
        let body_val = fl.lower_expr_moved_if_unique(body, Some(&ret_ty))?;
        if let Some(bb) = fl.cur_bb {
            fl.func.set_terminator(bb, Terminator::Return(body_val));
        }
        self.old_bag = fl.old_bag.take();
        let finished = fl.func;
        let fn_id = self.lowerer.program.alloc_fn(finished);

        Ok(Some(self.materialize_rvalue(
            Rvalue::Closure {
                fn_id,
                captures: capture_args,
            },
            fn_ty,
        )))
    }

    fn collect_closure_capture_usage(
        &self,
        expr: &Expr,
        bound: &mut Vec<HashSet<String>>,
        consuming: bool,
        mutated: &mut HashSet<String>,
        consumed: &mut HashSet<String>,
    ) {
        let is_bound = |name: &str, stack: &[HashSet<String>]| -> bool {
            stack.iter().rev().any(|s| s.contains(name))
        };
        let cur = unwrap_parens(expr);
        match &cur.kind {
            ExprKind::SelfRef => {
                if consuming && !is_bound("self", bound) && self.lookup_local("self").is_some() {
                    consumed.insert("self".to_string());
                }
            }
            ExprKind::Ident(name) => {
                if consuming && !is_bound(name, bound) && self.lookup_local(name).is_some() {
                    consumed.insert(name.clone());
                }
            }
            ExprKind::Tuple(es) | ExprKind::Array(es) => {
                for e in es {
                    self.collect_closure_capture_usage(e, bound, true, mutated, consumed);
                }
            }
            ExprKind::ArrayRepeat { elem, count } => {
                self.collect_closure_capture_usage(elem, bound, true, mutated, consumed);
                self.collect_closure_capture_usage(count, bound, false, mutated, consumed);
            }
            ExprKind::Unary { expr: inner, .. } | ExprKind::Await(inner) | ExprKind::Try(inner) => {
                self.collect_closure_capture_usage(inner, bound, consuming, mutated, consumed);
            }
            ExprKind::Field { base, .. } => {
                self.collect_closure_capture_usage(base, bound, false, mutated, consumed);
            }
            ExprKind::Binary { lhs, rhs, .. }
            | ExprKind::Index {
                base: lhs,
                index: rhs,
            } => {
                self.collect_closure_capture_usage(lhs, bound, false, mutated, consumed);
                self.collect_closure_capture_usage(rhs, bound, false, mutated, consumed);
            }
            ExprKind::Call { callee, args } => {
                let callee_unwrapped = unwrap_parens(callee);
                if let ExprKind::Ident(n) = &callee_unwrapped.kind {
                    if (n == "size_of" || n == "align_of")
                        && !is_bound(n, bound)
                        && self.lookup_local(n).is_none()
                    {
                        return;
                    }
                }
                self.collect_closure_capture_usage(
                    callee_unwrapped,
                    bound,
                    false,
                    mutated,
                    consumed,
                );

                let mut param_specs: Vec<(Option<String>, ParamMode)> = Vec::new();
                if let ExprKind::Ident(name) = &callee_unwrapped.kind {
                    if is_bound(name, bound) || self.lookup_local(name).is_some() {
                        let cty = if !is_bound(name, bound) {
                            self.lookup_local(name)
                                .map(|id| unwrap_ref_ty(&self.func.locals[id.0].ty))
                                .unwrap_or_else(|| self.expr_ty(callee_unwrapped))
                        } else {
                            self.expr_ty(callee_unwrapped)
                        };
                        if let Ty::Fn { params, .. } = cty {
                            param_specs = params.iter().map(|(m, _)| (None, *m)).collect();
                        }
                    } else if matches!(name.as_str(), "Some" | "Ok" | "Err") {
                        param_specs = vec![(None, ParamMode::Take); args.len()];
                    } else if let Some(sinfo) = self.lowerer.symbols().structs.get(name) {
                        param_specs = sinfo
                            .fields
                            .iter()
                            .map(|f| (Some(f.name.clone()), ParamMode::Take))
                            .collect();
                    } else if let Some(finfo) = self
                        .inline_mod
                        .as_ref()
                        .and_then(|mname| {
                            self.lowerer
                                .symbols()
                                .mod_fns
                                .get(&(mname.clone(), name.clone()))
                        })
                        .or_else(|| self.lowerer.symbols().lookup_fn(&self.current_module, name))
                    {
                        param_specs = finfo
                            .params
                            .iter()
                            .filter(|p| !p.is_self)
                            .map(|p| (p.name.clone(), p.mode))
                            .collect();
                    }
                } else if let ExprKind::Field { base, field } = &callee_unwrapped.kind {
                    let base_unwrapped = unwrap_parens(base);
                    let mut resolved_assoc = false;
                    if let ExprKind::Ident(head) = &base_unwrapped.kind {
                        if !is_bound(head, bound) && self.lookup_local(head).is_none() {
                            if self.lowerer.symbols().enums.contains_key(head) {
                                param_specs = vec![(None, ParamMode::Take); args.len()];
                                resolved_assoc = true;
                            } else if let Some(finfo) = self
                                .lowerer
                                .symbols()
                                .mod_fns
                                .get(&(head.clone(), field.clone()))
                                .or_else(|| self.lowerer.symbols().lookup_cap_op(head, field))
                                .or_else(|| self.lowerer.symbols().lookup_method(head, field))
                            {
                                param_specs = finfo
                                    .params
                                    .iter()
                                    .filter(|p| !p.is_self)
                                    .map(|p| (p.name.clone(), p.mode))
                                    .collect();
                                resolved_assoc = true;
                            }
                        }
                    }
                    if !resolved_assoc {
                        let recv_ty = self.expr_ty(base);
                        let unwrapped = unwrap_ref_ty(&recv_ty);
                        let mut found_method = false;
                        if let Some(rname) = type_head_name(&unwrapped) {
                            if let Some(minfo) = self.lowerer.symbols().lookup_method(&rname, field)
                            {
                                found_method = true;
                                if let Some(first) = minfo.params.first().filter(|p| p.is_self) {
                                    if first.mode == ParamMode::Inout {
                                        if let Some(root) = expr_place_root(base) {
                                            if !is_bound(&root, bound)
                                                && self.lookup_local(&root).is_some()
                                            {
                                                mutated.insert(root);
                                            }
                                        }
                                    } else if first.mode == ParamMode::Take {
                                        if let Some(root) = expr_place_root(base) {
                                            if !is_bound(&root, bound)
                                                && self.lookup_local(&root).is_some()
                                            {
                                                consumed.insert(root);
                                            }
                                        }
                                    }
                                }
                                param_specs = minfo
                                    .params
                                    .iter()
                                    .filter(|p| !p.is_self)
                                    .map(|p| (p.name.clone(), p.mode))
                                    .collect();
                            }
                        }
                        if !found_method {
                            if let Ty::Fn { params, .. } = self.expr_ty(callee_unwrapped) {
                                param_specs = params.iter().map(|(m, _)| (None, *m)).collect();
                            }
                        }
                    }
                } else if let Ty::Fn { params, .. } = self.expr_ty(callee_unwrapped) {
                    param_specs = params.iter().map(|(m, _)| (None, *m)).collect();
                }

                for (i, a) in args.iter().enumerate() {
                    let mode = if let Some(ref aname) = a.name {
                        param_specs
                            .iter()
                            .find(|(pname, _)| pname.as_deref() == Some(aname.as_str()))
                            .map(|(_, m)| *m)
                            .unwrap_or(ParamMode::Borrow)
                    } else {
                        param_specs
                            .get(i)
                            .map(|(_, m)| *m)
                            .unwrap_or(ParamMode::Borrow)
                    };
                    if a.is_inout || mode == ParamMode::Inout {
                        if let Some(root) = expr_place_root(&a.value) {
                            if !is_bound(&root, bound) && self.lookup_local(&root).is_some() {
                                mutated.insert(root);
                            }
                        }
                    }
                    self.collect_closure_capture_usage(
                        &a.value,
                        bound,
                        mode == ParamMode::Take,
                        mutated,
                        consumed,
                    );
                }
            }
            ExprKind::Closure {
                params: inner_params,
                body: inner_body,
            } => {
                bound.push(inner_params.iter().map(|p| p.name.clone()).collect());
                self.collect_closure_capture_usage(inner_body, bound, false, mutated, consumed);
                bound.pop();
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                self.collect_closure_capture_usage(cond, bound, false, mutated, consumed);
                self.collect_closure_capture_usage_block(
                    then_block,
                    bound,
                    consuming && else_branch.is_some(),
                    mutated,
                    consumed,
                );
                if let Some(eb) = else_branch {
                    self.collect_closure_capture_usage(eb, bound, consuming, mutated, consumed);
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                let scrut_ty = self.expr_ty(scrutinee);
                let scrut_errs = self.raw_expr_errors(scrutinee);
                let binds_any =
                    self.match_arms_consume_unique(arms, &scrut_ty, scrut_errs.as_ref());
                self.collect_closure_capture_usage(scrutinee, bound, binds_any, mutated, consumed);
                for arm in arms {
                    let mut pat_names = HashSet::new();
                    collect_pattern_names(&arm.pattern, &mut pat_names);
                    bound.push(pat_names);
                    match &arm.body {
                        ArmBody::Expr(e) => {
                            self.collect_closure_capture_usage(
                                e, bound, consuming, mutated, consumed,
                            );
                        }
                        ArmBody::Fail(e) | ArmBody::Return(Some(e)) => {
                            self.collect_closure_capture_usage(e, bound, true, mutated, consumed);
                        }
                        ArmBody::Return(None) | ArmBody::Break | ArmBody::Continue => {}
                    }
                    bound.pop();
                }
            }
            ExprKind::Unsafe(b) | ExprKind::Comptime(b) | ExprKind::Block(b) => {
                self.collect_closure_capture_usage_block(b, bound, consuming, mutated, consumed);
            }
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Str(_)
            | ExprKind::Char(_)
            | ExprKind::Bool(_)
            | ExprKind::Error => {}
        }
    }

    fn collect_closure_capture_usage_block(
        &self,
        block: &Block,
        bound: &mut Vec<HashSet<String>>,
        consuming_tail: bool,
        mutated: &mut HashSet<String>,
        consumed: &mut HashSet<String>,
    ) {
        bound.push(HashSet::new());
        let len = block.stmts.len();
        for (idx, stmt) in block.stmts.iter().enumerate() {
            let is_last = idx + 1 == len;
            match &stmt.kind {
                StmtKind::Let { pattern, value, .. } => {
                    self.collect_closure_capture_usage(value, bound, true, mutated, consumed);
                    if let Some(top) = bound.last_mut() {
                        collect_pattern_names(pattern, top);
                    }
                }
                StmtKind::Return(Some(e)) | StmtKind::Fail(e) => {
                    self.collect_closure_capture_usage(e, bound, true, mutated, consumed);
                }
                StmtKind::Expr(e) => {
                    self.collect_closure_capture_usage(
                        e,
                        bound,
                        is_last && consuming_tail,
                        mutated,
                        consumed,
                    );
                }
                StmtKind::Assign { target, value } => {
                    if let Some(root) = expr_place_root(target) {
                        let is_bound_root = bound.iter().rev().any(|s| s.contains(&root));
                        if !is_bound_root && self.lookup_local(&root).is_some() {
                            mutated.insert(root);
                        }
                    }
                    self.collect_closure_capture_usage(target, bound, false, mutated, consumed);
                    self.collect_closure_capture_usage(value, bound, true, mutated, consumed);
                }
                StmtKind::While {
                    cond,
                    clauses,
                    body,
                } => {
                    self.collect_closure_capture_usage(cond, bound, false, mutated, consumed);
                    for c in clauses {
                        match c {
                            LoopClause::Invariant(e, _) | LoopClause::Decreases(e, _) => {
                                self.collect_closure_capture_usage(
                                    e, bound, false, mutated, consumed,
                                );
                            }
                        }
                    }
                    self.collect_closure_capture_usage_block(body, bound, false, mutated, consumed);
                }
                StmtKind::For {
                    is_inout,
                    pattern,
                    iter,
                    body,
                } => {
                    if *is_inout {
                        if let Some(root) = expr_place_root(iter) {
                            let is_bound_root = bound.iter().rev().any(|s| s.contains(&root));
                            if !is_bound_root && self.lookup_local(&root).is_some() {
                                mutated.insert(root);
                            }
                        }
                    }
                    self.collect_closure_capture_usage(iter, bound, false, mutated, consumed);
                    let mut pnames = HashSet::new();
                    collect_pattern_names(pattern, &mut pnames);
                    bound.push(pnames);
                    self.collect_closure_capture_usage_block(body, bound, false, mutated, consumed);
                    bound.pop();
                }
                StmtKind::With { bindings, body } => {
                    for b in bindings {
                        if b.is_inout {
                            if let Some(root) = expr_place_root(&b.value) {
                                let is_bound_root = bound.iter().rev().any(|s| s.contains(&root));
                                if !is_bound_root && self.lookup_local(&root).is_some() {
                                    mutated.insert(root);
                                }
                            }
                        }
                        self.collect_closure_capture_usage(
                            &b.value, bound, false, mutated, consumed,
                        );
                    }
                    self.collect_closure_capture_usage_block(
                        body,
                        bound,
                        is_last && consuming_tail,
                        mutated,
                        consumed,
                    );
                }
                StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            }
        }
        bound.pop();
    }

    fn collect_free_vars(
        &self,
        expr: &Expr,
        bound: &mut Vec<HashSet<String>>,
        free: &mut BTreeSet<String>,
    ) {
        let is_bound = |name: &str, stack: &[HashSet<String>]| -> bool {
            stack.iter().rev().any(|s| s.contains(name))
        };
        match &expr.kind {
            ExprKind::SelfRef => {
                if !is_bound("self", bound) && self.lookup_local("self").is_some() {
                    free.insert("self".to_string());
                }
            }
            ExprKind::Ident(name) => {
                if !is_bound(name, bound) {
                    if self.lookup_local(name).is_some() {
                        free.insert(name.clone());
                    } else if self.is_struct_invariant_field(name) {
                        free.insert("self".to_string());
                    }
                }
            }
            ExprKind::Tuple(es) | ExprKind::Array(es) => {
                for e in es {
                    self.collect_free_vars(e, bound, free);
                }
            }
            ExprKind::ArrayRepeat { elem, count } => {
                self.collect_free_vars(elem, bound, free);
                self.collect_free_vars(count, bound, free);
            }
            ExprKind::Unary { expr: inner, .. }
            | ExprKind::Await(inner)
            | ExprKind::Try(inner)
            | ExprKind::Field { base: inner, .. } => {
                self.collect_free_vars(inner, bound, free);
            }
            ExprKind::Binary { lhs, rhs, .. }
            | ExprKind::Index {
                base: lhs,
                index: rhs,
            } => {
                self.collect_free_vars(lhs, bound, free);
                self.collect_free_vars(rhs, bound, free);
            }
            ExprKind::Call { callee, args } => {
                if let ExprKind::Ident(n) = &unwrap_parens(callee).kind {
                    if (n == "size_of" || n == "align_of")
                        && !is_bound(n, bound)
                        && self.lookup_local(n).is_none()
                    {
                        return;
                    }
                }
                self.collect_free_vars(callee, bound, free);
                for a in args {
                    self.collect_free_vars(&a.value, bound, free);
                }
            }
            ExprKind::Closure { params, body } => {
                bound.push(params.iter().map(|p| p.name.clone()).collect());
                self.collect_free_vars(body, bound, free);
                bound.pop();
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                self.collect_free_vars(cond, bound, free);
                self.collect_free_vars_block(then_block, bound, free);
                if let Some(eb) = else_branch {
                    self.collect_free_vars(eb, bound, free);
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.collect_free_vars(scrutinee, bound, free);
                for arm in arms {
                    let mut pat_names = HashSet::new();
                    collect_pattern_names(&arm.pattern, &mut pat_names);
                    bound.push(pat_names);
                    match &arm.body {
                        ArmBody::Expr(e) | ArmBody::Fail(e) => {
                            self.collect_free_vars(e, bound, free);
                        }
                        ArmBody::Return(Some(e)) => self.collect_free_vars(e, bound, free),
                        ArmBody::Return(None) | ArmBody::Break | ArmBody::Continue => {}
                    }
                    bound.pop();
                }
            }
            ExprKind::Unsafe(b) | ExprKind::Comptime(b) | ExprKind::Block(b) => {
                self.collect_free_vars_block(b, bound, free);
            }
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Str(_)
            | ExprKind::Char(_)
            | ExprKind::Bool(_)
            | ExprKind::Error => {}
        }
    }

    fn collect_free_vars_block(
        &self,
        block: &Block,
        bound: &mut Vec<HashSet<String>>,
        free: &mut BTreeSet<String>,
    ) {
        bound.push(HashSet::new());
        for stmt in &block.stmts {
            match &stmt.kind {
                StmtKind::Let { pattern, value, .. } => {
                    self.collect_free_vars(value, bound, free);
                    if let Some(top) = bound.last_mut() {
                        collect_pattern_names(pattern, top);
                    }
                }
                StmtKind::Return(Some(e)) | StmtKind::Fail(e) | StmtKind::Expr(e) => {
                    self.collect_free_vars(e, bound, free);
                }
                StmtKind::Assign { target, value } => {
                    self.collect_free_vars(target, bound, free);
                    self.collect_free_vars(value, bound, free);
                }
                StmtKind::While {
                    cond,
                    clauses,
                    body,
                } => {
                    self.collect_free_vars(cond, bound, free);
                    for c in clauses {
                        match c {
                            LoopClause::Invariant(e, _) | LoopClause::Decreases(e, _) => {
                                self.collect_free_vars(e, bound, free);
                            }
                        }
                    }
                    self.collect_free_vars_block(body, bound, free);
                }
                StmtKind::For {
                    pattern,
                    iter,
                    body,
                    ..
                } => {
                    self.collect_free_vars(iter, bound, free);
                    let mut pnames = HashSet::new();
                    collect_pattern_names(pattern, &mut pnames);
                    bound.push(pnames);
                    self.collect_free_vars_block(body, bound, free);
                    bound.pop();
                }
                StmtKind::With { bindings, body } => {
                    for b in bindings {
                        self.collect_free_vars(&b.value, bound, free);
                    }
                    self.collect_free_vars_block(body, bound, free);
                }
                StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            }
        }
        bound.pop();
    }

    fn lower_if(
        &mut self,
        cond: &Expr,
        then_block: &Block,
        else_branch: Option<&Expr>,
        expected: Option<&Ty>,
        full_expr: &Expr,
    ) -> Result<Option<Operand>, String> {
        let cond_op = match self.lower_expr(cond, Some(&Ty::Prim(PrimTy::Bool)))? {
            Some(v) => v,
            None => return Ok(None),
        };

        let is_val = else_branch.is_some();
        let res_ty = if is_val {
            expected
                .filter(|t| !matches!(t, Ty::IntVar | Ty::FloatVar | Ty::StrLit | Ty::Error))
                .cloned()
                .unwrap_or_else(|| self.expr_ty(full_expr))
        } else {
            Ty::Prim(PrimTy::Unit)
        };
        let res_place = self.alloc_temp_untracked(res_ty);

        let then_bb = self.func.alloc_block();
        let else_bb = self.func.alloc_block();
        let join_bb = self.func.alloc_block();

        self.set_terminator(Terminator::Branch {
            cond: cond_op,
            then_bb,
            else_bb,
        });

        let base_live = self.snapshot_live_uniques();
        let mut reaching_live: Vec<Vec<Vec<LocalId>>> = Vec::new();

        self.cur_bb = Some(then_bb);
        let then_val = self.lower_block(then_block, is_val, expected)?;
        if self.cur_bb.is_some() {
            if let Some(v) = then_val {
                self.push_stmt(MirStmt::Assign(res_place.clone(), Rvalue::Use(v)));
            } else {
                self.push_stmt(MirStmt::Assign(
                    res_place.clone(),
                    Rvalue::Use(Operand::Const(MirConst::Unit)),
                ));
            }
            reaching_live.push(self.snapshot_live_uniques());
            self.set_terminator(Terminator::Goto(join_bb));
        }

        self.restore_live_uniques(&base_live);
        self.cur_bb = Some(else_bb);
        if let Some(eb) = else_branch {
            let else_val = self.lower_expr_moved_if_unique(eb, expected)?;
            if self.cur_bb.is_some() {
                self.push_stmt(MirStmt::Assign(res_place.clone(), Rvalue::Use(else_val)));
                reaching_live.push(self.snapshot_live_uniques());
                self.set_terminator(Terminator::Goto(join_bb));
            }
        } else {
            self.push_stmt(MirStmt::Assign(
                res_place.clone(),
                Rvalue::Use(Operand::Const(MirConst::Unit)),
            ));
            reaching_live.push(self.snapshot_live_uniques());
            self.set_terminator(Terminator::Goto(join_bb));
        }

        if reaching_live.is_empty() {
            self.func.set_terminator(join_bb, Terminator::Unreachable);
            self.cur_bb = None;
            Ok(None)
        } else {
            self.intersect_live_uniques(base_live.len(), &reaching_live);
            self.cur_bb = Some(join_bb);
            self.track_unique(res_place.local);
            Ok(Some(self.operand_for_place(res_place, true)))
        }
    }

    fn lower_match(
        &mut self,
        scrutinee: &Expr,
        arms: &[MatchArm],
        expected: Option<&Ty>,
        full_expr: &Expr,
    ) -> Result<Option<Operand>, String> {
        let scrut_ty = self.expr_ty(scrutinee);
        let scrut_errs = self.raw_expr_errors(scrutinee);
        let consumes_scrutinee = !self.is_borrowed_place(scrutinee)
            && self.match_arms_consume_unique(arms, &scrut_ty, scrut_errs.as_ref());

        let scrut_op = if consumes_scrutinee || !self.is_place_expr(scrutinee) {
            self.lower_expr_moved_if_unique(scrutinee, None)?
        } else {
            self.lower_expr(scrutinee, None)?
                .unwrap_or(Operand::Const(MirConst::Unit))
        };
        if self.cur_bb.is_none() {
            return Ok(None);
        }
        let scrut_place = self.alloc_temp_untracked(scrut_ty.clone());
        self.push_stmt(MirStmt::Assign(
            scrut_place.clone(),
            Rvalue::Use(scrut_op.clone()),
        ));
        let scrut_owned =
            matches!(scrut_op, Operand::Move(_)) && self.func.locals[scrut_place.local.0].is_unique;
        if scrut_owned {
            self.track_unique(scrut_place.local);
        }

        let res_ty = expected
            .filter(|t| !matches!(t, Ty::IntVar | Ty::FloatVar | Ty::StrLit | Ty::Error))
            .cloned()
            .unwrap_or_else(|| self.expr_ty(full_expr));
        let res_place = self.alloc_temp_untracked(res_ty);
        let join_bb = self.func.alloc_block();

        let base_live = self.snapshot_live_uniques();
        let mut reaching_live: Vec<Vec<Vec<LocalId>>> = Vec::new();

        for arm in arms {
            if self.cur_bb.is_none() {
                break;
            }
            let next_arm_bb = self.func.alloc_block();
            self.restore_live_uniques(&base_live);
            self.push_scope();
            let matched = self.lower_pattern_test_and_bind(
                &scrut_place,
                &scrut_ty,
                &arm.pattern,
                next_arm_bb,
                scrut_errs.as_ref(),
                scrut_owned,
            )?;
            if matched {
                match &arm.body {
                    ArmBody::Expr(e) => {
                        let arm_val = self.lower_expr_moved_if_unique(e, expected)?;
                        if self.cur_bb.is_some() {
                            self.push_stmt(MirStmt::Assign(
                                res_place.clone(),
                                Rvalue::Use(arm_val),
                            ));
                            let mut snap = self.snapshot_live_uniques();
                            snap.truncate(base_live.len());
                            reaching_live.push(snap);
                            self.set_terminator(Terminator::Goto(join_bb));
                        }
                    }
                    ArmBody::Fail(e) => {
                        let err_val = self.lower_expr_moved_if_unique(e, None)?;
                        if self.cur_bb.is_some() {
                            let err_ty = self.expr_ty(e);
                            self.emit_fail_value(err_val, err_ty, &arm.span);
                        }
                    }
                    ArmBody::Return(opt_e) => {
                        let ret_ty = self.func.ret_ty.clone();
                        let val = match opt_e {
                            Some(e) => self.lower_expr_moved_if_unique(e, Some(&ret_ty))?,
                            None => Operand::Const(MirConst::Unit),
                        };
                        if self.cur_bb.is_some() {
                            self.emit_return_value(val, ret_ty, &arm.span);
                        }
                    }
                    ArmBody::Break => {
                        self.emit_loop_break()?;
                    }
                    ArmBody::Continue => {
                        self.emit_loop_continue()?;
                    }
                }
            }
            self.pop_scope();
            self.cur_bb = Some(next_arm_bb);
        }

        if let Some(rem_bb) = self.cur_bb.take() {
            self.func.set_terminator(
                rem_bb,
                Terminator::Trap {
                    kind: "MatchNonExhaustive".into(),
                    message: "non-exhaustive match".into(),
                    span: full_expr.span.clone(),
                },
            );
        }

        if reaching_live.is_empty() {
            self.func.set_terminator(join_bb, Terminator::Unreachable);
            self.cur_bb = None;
            Ok(None)
        } else {
            self.restore_live_uniques(&base_live);
            self.intersect_live_uniques(base_live.len(), &reaching_live);
            if scrut_owned {
                self.mark_consumed(scrut_place.local);
            }
            self.cur_bb = Some(join_bb);
            self.track_unique(res_place.local);
            Ok(Some(self.operand_for_place(res_place, true)))
        }
    }

    fn emit_match_branch_test(
        &mut self,
        scrut_place: &Place,
        test: MatchTestKind,
        fail_bb: BlockId,
    ) {
        let cond = self.materialize_rvalue(
            Rvalue::MatchTest {
                scrutinee: Operand::Copy(scrut_place.clone()),
                test,
            },
            Ty::Prim(PrimTy::Bool),
        );
        let ok_bb = self.func.alloc_block();
        self.set_terminator(Terminator::Branch {
            cond,
            then_bb: ok_bb,
            else_bb: fail_bb,
        });
        self.cur_bb = Some(ok_bb);
    }

    fn lower_pattern_test_and_bind(
        &mut self,
        scrut_place: &Place,
        scrut_ty: &Ty,
        pat: &Pattern,
        fail_bb: BlockId,
        scrut_errs: Option<&BTreeSet<String>>,
        scrut_owned: bool,
    ) -> Result<bool, String> {
        match &pat.kind {
            PatternKind::Error => {
                if scrut_owned {
                    self.mark_consumed(scrut_place.local);
                }
                Ok(true)
            }
            PatternKind::Ident(name) => {
                if name == "_" {
                    return Ok(true);
                }
                if name == "None" {
                    self.emit_match_branch_test(scrut_place, MatchTestKind::IsNone, fail_bb);
                    if scrut_owned {
                        self.mark_consumed(scrut_place.local);
                    }
                    return Ok(true);
                }
                let concrete = default_ty(scrut_ty);
                let is_unique = scrut_owned && self.lowerer.is_unique_ty(&concrete);
                let local = self
                    .func
                    .alloc_local(Some(name.clone()), concrete, false, is_unique);
                let val = if is_unique {
                    self.mark_consumed(scrut_place.local);
                    Operand::Move(scrut_place.clone())
                } else {
                    Operand::Copy(scrut_place.clone())
                };
                self.push_stmt(MirStmt::Assign(Place::local(local), Rvalue::Use(val)));
                self.bind_local(name.clone(), local);
                Ok(true)
            }
            PatternKind::Bool(b) => {
                self.emit_match_branch_test(scrut_place, MatchTestKind::Bool(*b), fail_bb);
                Ok(true)
            }
            PatternKind::Int(raw) => {
                let v = parse_int_lit(raw)?;
                self.emit_match_branch_test(scrut_place, MatchTestKind::Int(v), fail_bb);
                Ok(true)
            }
            PatternKind::Float(raw) => {
                let v = parse_float_lit(raw)?;
                self.emit_match_branch_test(scrut_place, MatchTestKind::Float(v), fail_bb);
                Ok(true)
            }
            PatternKind::Str(raw) => {
                let s = unescape_str_lit(raw);
                self.emit_match_branch_test(scrut_place, MatchTestKind::Str(s), fail_bb);
                Ok(true)
            }
            PatternKind::Char(raw) => {
                let c = unescape_char_lit(raw)?;
                self.emit_match_branch_test(scrut_place, MatchTestKind::Char(c), fail_bb);
                Ok(true)
            }
            PatternKind::Path(segs) => {
                if segs.as_slice() == ["None"] || segs.as_slice() == ["Option", "None"] {
                    self.emit_match_branch_test(scrut_place, MatchTestKind::IsNone, fail_bb);
                } else if segs.len() == 2 {
                    self.emit_match_branch_test(
                        scrut_place,
                        MatchTestKind::EnumVariant {
                            enum_name: Some(segs[0].clone()),
                            variant: segs[1].clone(),
                        },
                        fail_bb,
                    );
                } else if let Some(variant) = segs.first() {
                    self.emit_match_branch_test(
                        scrut_place,
                        MatchTestKind::EnumVariant {
                            enum_name: type_head_name(scrut_ty),
                            variant: variant.clone(),
                        },
                        fail_bb,
                    );
                }
                if scrut_owned {
                    self.mark_consumed(scrut_place.local);
                }
                Ok(true)
            }
            PatternKind::Call { path, args } => {
                if path.as_slice() == ["Some"] || path.as_slice() == ["Option", "Some"] {
                    self.emit_match_branch_test(scrut_place, MatchTestKind::IsSome, fail_bb);
                    if let Some(sub) = args.first() {
                        let inner_ty = match scrut_ty {
                            Ty::Named { name, args: targs } if name == "Option" => {
                                targs.first().map(default_ty).unwrap_or(Ty::Error)
                            }
                            _ => Ty::Error,
                        };
                        let payload_place = self.alloc_temp_untracked(inner_ty.clone());
                        self.push_stmt(MirStmt::Assign(
                            payload_place.clone(),
                            Rvalue::ExtractField {
                                base: Operand::Copy(scrut_place.clone()),
                                index: 0,
                            },
                        ));
                        if scrut_owned {
                            self.mark_consumed(scrut_place.local);
                        }
                        let payload_owned =
                            scrut_owned && self.func.locals[payload_place.local.0].is_unique;
                        if payload_owned {
                            self.track_unique(payload_place.local);
                        }
                        return self.lower_pattern_test_and_bind(
                            &payload_place,
                            &inner_ty,
                            sub,
                            fail_bb,
                            None,
                            payload_owned,
                        );
                    }
                    if scrut_owned {
                        self.mark_consumed(scrut_place.local);
                    }
                    return Ok(true);
                }
                if path.as_slice() == ["Ok"] {
                    self.emit_match_branch_test(scrut_place, MatchTestKind::IsOk, fail_bb);
                    if let Some(sub) = args.first() {
                        let inner_ty = default_ty(scrut_ty);
                        let payload_place = self.alloc_temp_untracked(inner_ty.clone());
                        self.push_stmt(MirStmt::Assign(
                            payload_place.clone(),
                            Rvalue::ExtractField {
                                base: Operand::Copy(scrut_place.clone()),
                                index: 0,
                            },
                        ));
                        if scrut_owned {
                            self.mark_consumed(scrut_place.local);
                        }
                        let payload_owned =
                            scrut_owned && self.func.locals[payload_place.local.0].is_unique;
                        if payload_owned {
                            self.track_unique(payload_place.local);
                        }
                        return self.lower_pattern_test_and_bind(
                            &payload_place,
                            &inner_ty,
                            sub,
                            fail_bb,
                            None,
                            payload_owned,
                        );
                    }
                    if scrut_owned {
                        self.mark_consumed(scrut_place.local);
                    }
                    return Ok(true);
                }
                if path.as_slice() == ["Err"] {
                    self.emit_match_branch_test(scrut_place, MatchTestKind::IsErr, fail_bb);
                    if scrut_owned {
                        self.mark_consumed(scrut_place.local);
                    }
                    if let Some(sub) = args.first() {
                        let err_ty = infer_err_pattern_ty(sub, scrut_errs).unwrap_or(Ty::Error);
                        let payload_place = self.alloc_temp_untracked(err_ty.clone());
                        self.push_stmt(MirStmt::Assign(
                            payload_place.clone(),
                            Rvalue::ExtractField {
                                base: Operand::Copy(scrut_place.clone()),
                                index: 0,
                            },
                        ));
                        return self.lower_pattern_test_and_bind(
                            &payload_place,
                            &err_ty,
                            sub,
                            fail_bb,
                            None,
                            false,
                        );
                    }
                    return Ok(true);
                }

                let (enum_name, variant) = if path.len() == 2 {
                    (Some(path[0].clone()), path[1].clone())
                } else {
                    (
                        type_head_name(scrut_ty),
                        path.first().cloned().unwrap_or_default(),
                    )
                };
                self.emit_match_branch_test(
                    scrut_place,
                    MatchTestKind::EnumVariant {
                        enum_name: enum_name.clone(),
                        variant: variant.clone(),
                    },
                    fail_bb,
                );
                let payload_tys =
                    self.resolve_enum_payload_tys(enum_name.as_deref(), &variant, scrut_ty);
                let mut extracted = Vec::with_capacity(args.len());
                for (idx, _) in args.iter().enumerate() {
                    let pty = payload_tys.get(idx).cloned().unwrap_or(Ty::Error);
                    let payload_place = self.alloc_temp_untracked(pty.clone());
                    self.push_stmt(MirStmt::Assign(
                        payload_place.clone(),
                        Rvalue::ExtractField {
                            base: Operand::Copy(scrut_place.clone()),
                            index: idx,
                        },
                    ));
                    extracted.push((payload_place, pty));
                }
                if scrut_owned {
                    self.mark_consumed(scrut_place.local);
                }
                for (payload_place, _) in &extracted {
                    if scrut_owned && self.func.locals[payload_place.local.0].is_unique {
                        self.track_unique(payload_place.local);
                    }
                }
                for ((payload_place, pty), sub) in extracted.iter().zip(args.iter()) {
                    let payload_owned =
                        scrut_owned && self.func.locals[payload_place.local.0].is_unique;
                    self.lower_pattern_test_and_bind(
                        payload_place,
                        pty,
                        sub,
                        fail_bb,
                        None,
                        payload_owned,
                    )?;
                }
                Ok(true)
            }
            PatternKind::Tuple(elems) => {
                if elems.is_empty() {
                    if scrut_owned {
                        self.mark_consumed(scrut_place.local);
                    }
                    return Ok(true);
                }
                if elems.len() == 1 {
                    return self.lower_pattern_test_and_bind(
                        scrut_place,
                        scrut_ty,
                        &elems[0],
                        fail_bb,
                        scrut_errs,
                        scrut_owned,
                    );
                }
                self.emit_match_branch_test(
                    scrut_place,
                    MatchTestKind::TupleLen(elems.len()),
                    fail_bb,
                );
                let elem_tys: Vec<Ty> = match scrut_ty {
                    Ty::Tuple(ts) => ts.iter().map(default_ty).collect(),
                    _ => vec![Ty::Error; elems.len()],
                };
                let mut extracted = Vec::with_capacity(elems.len());
                for (idx, _) in elems.iter().enumerate() {
                    let ety = elem_tys.get(idx).cloned().unwrap_or(Ty::Error);
                    let elem_place = self.alloc_temp_untracked(ety.clone());
                    self.push_stmt(MirStmt::Assign(
                        elem_place.clone(),
                        Rvalue::ExtractField {
                            base: Operand::Copy(scrut_place.clone()),
                            index: idx,
                        },
                    ));
                    extracted.push((elem_place, ety));
                }
                if scrut_owned {
                    self.mark_consumed(scrut_place.local);
                }
                for (elem_place, _) in &extracted {
                    if scrut_owned && self.func.locals[elem_place.local.0].is_unique {
                        self.track_unique(elem_place.local);
                    }
                }
                for ((elem_place, ety), sub) in extracted.iter().zip(elems.iter()) {
                    let elem_owned = scrut_owned && self.func.locals[elem_place.local.0].is_unique;
                    self.lower_pattern_test_and_bind(
                        elem_place, ety, sub, fail_bb, None, elem_owned,
                    )?;
                }
                Ok(true)
            }
        }
    }

    fn resolve_enum_payload_tys(
        &self,
        enum_name: Option<&str>,
        variant: &str,
        scrut_ty: &Ty,
    ) -> Vec<Ty> {
        let Some(ename) = enum_name else {
            return Vec::new();
        };
        let Some(einfo) = self.lowerer.symbols().enums.get(ename) else {
            return Vec::new();
        };
        let Some(raw_payload) = einfo.variants.get(variant) else {
            return Vec::new();
        };
        let mut map = HashMap::new();
        if let Ty::Named { name, args } = scrut_ty {
            if name == ename {
                for (tp, arg) in einfo.type_params.iter().zip(args.iter()) {
                    map.insert(tp.clone(), arg.clone());
                }
            }
        }
        raw_payload
            .iter()
            .map(|t| default_ty(&t.subst(&map)))
            .collect()
    }

    fn pattern_binds_unique(
        &self,
        pat: &Pattern,
        scrut_ty: &Ty,
        scrut_errs: Option<&BTreeSet<String>>,
    ) -> bool {
        let errs_empty = scrut_errs.is_none_or(|e| e.is_empty());
        match &pat.kind {
            PatternKind::Ident(name) => {
                name != "None"
                    && name != "_"
                    && errs_empty
                    && self.lowerer.is_unique_ty(&default_ty(scrut_ty))
            }
            PatternKind::Tuple(elems) => match elems.len() {
                0 => false,
                1 => self.pattern_binds_unique(&elems[0], scrut_ty, scrut_errs),
                _ => match scrut_ty {
                    Ty::Tuple(tys) => elems
                        .iter()
                        .zip(tys.iter())
                        .any(|(p, t)| self.pattern_binds_unique(p, &default_ty(t), scrut_errs)),
                    _ => false,
                },
            },
            PatternKind::Call { path, args } => {
                if path.as_slice() == ["Some"] || path.as_slice() == ["Option", "Some"] {
                    let inner = match scrut_ty {
                        Ty::Named { name, args: targs } if name == "Option" => {
                            targs.first().map(default_ty).unwrap_or(Ty::Error)
                        }
                        _ => Ty::Error,
                    };
                    args.first()
                        .is_some_and(|p| self.pattern_binds_unique(p, &inner, None))
                } else if path.as_slice() == ["Ok"] {
                    args.first()
                        .is_some_and(|p| self.pattern_binds_unique(p, scrut_ty, None))
                } else if path.as_slice() == ["Err"] {
                    false
                } else {
                    let (enum_name, variant) = if path.len() == 2 {
                        (Some(path[0].as_str()), path[1].as_str())
                    } else {
                        (None, path.first().map(String::as_str).unwrap_or(""))
                    };
                    let head_name = enum_name
                        .map(str::to_string)
                        .or_else(|| type_head_name(scrut_ty));
                    let payload_tys =
                        self.resolve_enum_payload_tys(head_name.as_deref(), variant, scrut_ty);
                    args.iter()
                        .zip(payload_tys.iter())
                        .any(|(p, pt)| self.pattern_binds_unique(p, pt, None))
                }
            }
            _ => false,
        }
    }

    fn pattern_binds_ok_unique(&self, pat: &Pattern, scrut_ty: &Ty) -> bool {
        match &pat.kind {
            PatternKind::Call { path, args } if path.as_slice() == ["Ok"] => args
                .first()
                .is_some_and(|p| self.pattern_binds_unique(p, scrut_ty, None)),
            PatternKind::Tuple(elems) if elems.len() == 1 => {
                self.pattern_binds_ok_unique(&elems[0], scrut_ty)
            }
            _ => false,
        }
    }

    fn match_arms_consume_unique(
        &self,
        arms: &[MatchArm],
        scrut_ty: &Ty,
        scrut_errs: Option<&BTreeSet<String>>,
    ) -> bool {
        if !self.lowerer.is_unique_ty(scrut_ty) {
            return false;
        }
        if scrut_errs.is_none_or(|e| e.is_empty()) {
            arms.iter()
                .any(|arm| self.pattern_binds_unique(&arm.pattern, scrut_ty, scrut_errs))
        } else {
            arms.iter()
                .any(|arm| self.pattern_binds_ok_unique(&arm.pattern, scrut_ty))
        }
    }
}

fn contains_type_param(ty: &Ty) -> bool {
    match ty {
        Ty::TypeParam(_) => true,
        Ty::Named { args, .. } => args.iter().any(contains_type_param),
        Ty::Tuple(elems) => elems.iter().any(contains_type_param),
        Ty::Array(elem, _) | Ty::Range(elem) => contains_type_param(elem),
        Ty::Fn { params, ret, .. } => {
            params.iter().any(|(_, t)| contains_type_param(t)) || contains_type_param(&ret.ty)
        }
        Ty::Prim(_) | Ty::IntVar | Ty::FloatVar | Ty::StrLit | Ty::ErrorUnion(_) | Ty::Error => {
            false
        }
    }
}

fn is_prelude(module_id: &str) -> bool {
    module_id == "<prelude>" || module_id.starts_with("<prelude>::")
}

fn is_ref_ty(ty: &Ty) -> bool {
    matches!(ty, Ty::Named { name, .. } if matches!(name.as_str(), "Ref" | "MutRef"))
}

fn unwrap_ref_ty(ty: &Ty) -> Ty {
    match ty {
        Ty::Named { name, args } if matches!(name.as_str(), "Ref" | "MutRef") => {
            args.first().cloned().unwrap_or(Ty::Error)
        }
        other => other.clone(),
    }
}

fn collection_elem_ty(ty: &Ty) -> Option<Ty> {
    match ty {
        Ty::Array(et, _) => Some(default_ty(et)),
        Ty::Named { name, args }
            if matches!(name.as_str(), "Slice" | "MutSlice" | "Vec" | "StaticSlice") =>
        {
            args.first().map(default_ty)
        }
        _ => None,
    }
}

fn default_ty(ty: &Ty) -> Ty {
    match ty {
        Ty::IntVar => Ty::Prim(PrimTy::I64),
        Ty::FloatVar => Ty::Prim(PrimTy::F64),
        Ty::StrLit => Ty::Prim(PrimTy::StaticStr),
        Ty::Tuple(elems) => Ty::Tuple(elems.iter().map(default_ty).collect()),
        Ty::Array(elem, len) => Ty::Array(Box::new(default_ty(elem)), *len),
        Ty::Range(inner) => Ty::Range(Box::new(default_ty(inner))),
        Ty::Fn { params, ret, uses } => Ty::Fn {
            params: params.iter().map(|(m, t)| (*m, default_ty(t))).collect(),
            ret: Box::new(faro_types::ty::RetTy {
                ty: default_ty(&ret.ty),
                errors: ret.errors.clone(),
            }),
            uses: uses.clone(),
        },
        Ty::Named { name, args } => Ty::Named {
            name: name.clone(),
            args: args.iter().map(default_ty).collect(),
        },
        other => other.clone(),
    }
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

fn unwrap_await_and_parens(mut expr: &Expr) -> &Expr {
    loop {
        expr = unwrap_parens(expr);
        if let ExprKind::Await(inner) = &expr.kind {
            expr = inner;
        } else {
            return expr;
        }
    }
}

fn resolve_contract_err_ty(symbols: &SymbolTable, ret: &Option<RetType>) -> Ty {
    let mut errs = BTreeSet::new();
    if let Some(rt) = ret {
        for ep in &rt.errors {
            let name = ep.segments.join(".");
            if symbols.enums.contains_key(&name) {
                errs.insert(name);
            }
        }
    }
    if errs.len() == 1 {
        Ty::Named {
            name: errs.into_iter().next().unwrap(),
            args: vec![],
        }
    } else if errs.is_empty() {
        Ty::Prim(PrimTy::Never)
    } else {
        Ty::ErrorUnion(errs)
    }
}

fn infer_err_pattern_ty(pat: &Pattern, scrut_errs: Option<&BTreeSet<String>>) -> Option<Ty> {
    match &pat.kind {
        PatternKind::Path(segs) | PatternKind::Call { path: segs, .. } if segs.len() == 2 => {
            Some(Ty::Named {
                name: segs[0].clone(),
                args: vec![],
            })
        }
        _ => match scrut_errs {
            Some(errs) if errs.len() == 1 => Some(Ty::Named {
                name: errs.iter().next().unwrap().clone(),
                args: vec![],
            }),
            Some(errs) if errs.len() > 1 => Some(Ty::ErrorUnion(errs.clone())),
            _ => None,
        },
    }
}

fn expr_place_root(expr: &Expr) -> Option<String> {
    let mut cur = unwrap_parens(expr);
    loop {
        match &cur.kind {
            ExprKind::Ident(name) => return Some(name.clone()),
            ExprKind::SelfRef => return Some("self".to_string()),
            ExprKind::Field { base, .. } | ExprKind::Index { base, .. } => {
                cur = unwrap_parens(base);
            }
            _ => return None,
        }
    }
}

fn collect_pattern_names(pat: &Pattern, out: &mut HashSet<String>) {
    match &pat.kind {
        PatternKind::Ident(n) if n != "_" && n != "None" => {
            out.insert(n.clone());
        }
        PatternKind::Tuple(ps) | PatternKind::Call { args: ps, .. } => {
            for p in ps {
                collect_pattern_names(p, out);
            }
        }
        _ => {}
    }
}

fn type_arg_name(expr: &Expr) -> String {
    match &unwrap_parens(expr).kind {
        ExprKind::Ident(s) => s.clone(),
        ExprKind::Field { base, field } => format!("{}.{field}", type_arg_name(base)),
        other => format!("{other:?}"),
    }
}

fn parse_int_lit(raw: &str) -> Result<i128, String> {
    let clean = raw.replace('_', "");
    let res = if let Some(hex) = clean
        .strip_prefix("0x")
        .or_else(|| clean.strip_prefix("0X"))
    {
        i128::from_str_radix(hex, 16)
    } else if let Some(bin) = clean
        .strip_prefix("0b")
        .or_else(|| clean.strip_prefix("0B"))
    {
        i128::from_str_radix(bin, 2)
    } else if let Some(oct) = clean
        .strip_prefix("0o")
        .or_else(|| clean.strip_prefix("0O"))
    {
        i128::from_str_radix(oct, 8)
    } else {
        clean.parse::<i128>()
    };
    res.map_err(|e| format!("invalid integer literal `{raw}`: {e}"))
}

fn parse_float_lit(raw: &str) -> Result<f64, String> {
    let clean = raw.replace('_', "");
    clean
        .parse::<f64>()
        .map_err(|e| format!("invalid float literal `{raw}`: {e}"))
}

fn unescape_str_lit(raw: &str) -> String {
    let inner = if raw.starts_with('"') && raw.ends_with('"') && raw.len() >= 2 {
        &raw[1..raw.len() - 1]
    } else {
        raw
    };
    unescape_inner(inner)
}

struct ParsedFnAttrs {
    is_test: bool,
    is_verify: bool,
    export_abi: Option<String>,
    section: Option<String>,
    is_interrupt: bool,
    is_panic_handler: bool,
}

fn parse_struct_attrs(attrs: &[Attr]) -> (bool, Option<usize>) {
    let is_packed = attrs.iter().any(|a| a.name == "packed");
    let align = attrs.iter().find(|a| a.name == "align").and_then(|a| {
        a.args.first().and_then(|arg| match arg {
            AttrArg::Int(raw) => parse_int_lit(raw)
                .ok()
                .and_then(|v| usize::try_from(v).ok()),
            _ => None,
        })
    });
    (is_packed, align)
}

fn parse_fn_attrs(attrs: &[Attr]) -> ParsedFnAttrs {
    let mut out = ParsedFnAttrs {
        is_test: false,
        is_verify: false,
        export_abi: None,
        section: None,
        is_interrupt: false,
        is_panic_handler: false,
    };
    for attr in attrs {
        match attr.name.as_str() {
            "test" => out.is_test = true,
            "verify" => out.is_verify = true,
            "interrupt" => out.is_interrupt = true,
            "panic_handler" => out.is_panic_handler = true,
            "export" => {
                out.export_abi = attr.args.first().and_then(|arg| match arg {
                    AttrArg::Str(s) => Some(unescape_str_lit(s)),
                    AttrArg::Ident(s) => Some(s.clone()),
                    _ => None,
                });
            }
            "section" => {
                out.section = attr.args.first().and_then(|arg| match arg {
                    AttrArg::Str(s) => Some(unescape_str_lit(s)),
                    AttrArg::Ident(s) => Some(s.clone()),
                    _ => None,
                });
            }
            _ => {}
        }
    }
    out
}

fn extract_comptime_size_assert(stmt: &Stmt) -> Option<MirComptimeSizeAssert> {
    let StmtKind::Expr(expr) = &stmt.kind else {
        return None;
    };
    let ExprKind::Call { callee, args } = &unwrap_parens(expr).kind else {
        return None;
    };
    let ExprKind::Ident(callee_name) = &unwrap_parens(callee).kind else {
        return None;
    };
    if callee_name != "assert" || args.is_empty() {
        return None;
    }
    let ExprKind::Binary {
        op: BinaryOp::Eq,
        lhs,
        rhs,
    } = &unwrap_parens(&args[0].value).kind
    else {
        return None;
    };
    let (type_name, is_align, expected) =
        match_size_or_align_eq(lhs, rhs).or_else(|| match_size_or_align_eq(rhs, lhs))?;
    Some(MirComptimeSizeAssert {
        type_name,
        is_align,
        expected,
        span: stmt.span.clone(),
    })
}

fn match_size_or_align_eq(call_side: &Expr, int_side: &Expr) -> Option<(String, bool, usize)> {
    let ExprKind::Call { callee, args } = &unwrap_parens(call_side).kind else {
        return None;
    };
    let ExprKind::Ident(fn_name) = &unwrap_parens(callee).kind else {
        return None;
    };
    let is_align = match fn_name.as_str() {
        "size_of" => false,
        "align_of" => true,
        _ => return None,
    };
    if args.len() != 1 {
        return None;
    }
    let type_name = type_arg_name(&args[0].value);
    let ExprKind::Int(raw) = &unwrap_parens(int_side).kind else {
        return None;
    };
    let expected = parse_int_lit(raw)
        .ok()
        .and_then(|v| usize::try_from(v).ok())?;
    Some((type_name, is_align, expected))
}

fn unescape_char_lit(raw: &str) -> Result<char, String> {
    let inner = if raw.starts_with('\'') && raw.ends_with('\'') && raw.len() >= 2 {
        &raw[1..raw.len() - 1]
    } else {
        raw
    };
    let unescaped = unescape_inner(inner);
    let mut chars = unescaped.chars();
    let ch = chars
        .next()
        .ok_or_else(|| format!("empty char literal `{raw}`"))?;
    Ok(ch)
}

fn unescape_inner(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('\\') => out.push('\\'),
                Some('"') => out.push('"'),
                Some('\'') => out.push('\''),
                Some('0') => out.push('\0'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn expr_label(expr: &Expr) -> String {
    match &unwrap_parens(expr).kind {
        ExprKind::Ident(s) => s.clone(),
        ExprKind::SelfRef => "self".to_string(),
        ExprKind::Int(s) | ExprKind::Float(s) | ExprKind::Str(s) | ExprKind::Char(s) => s.clone(),
        ExprKind::Bool(b) => b.to_string(),
        ExprKind::Field { base, field } => format!("{}.{field}", expr_label(base)),
        ExprKind::Index { base, index } => format!("{}[{}]", expr_label(base), expr_label(index)),
        ExprKind::Unary { op, expr: inner } => {
            let sym = match op {
                UnaryOp::Neg => "-",
                UnaryOp::Not => "!",
            };
            format!("{sym}{}", expr_label(inner))
        }
        ExprKind::Binary { op, lhs, rhs } => {
            let sym = match op {
                BinaryOp::Or => "||",
                BinaryOp::And => "&&",
                BinaryOp::Eq => "==",
                BinaryOp::Ne => "!=",
                BinaryOp::Lt => "<",
                BinaryOp::Le => "<=",
                BinaryOp::Gt => ">",
                BinaryOp::Ge => ">=",
                BinaryOp::Range => "..",
                BinaryOp::BitOr => "|",
                BinaryOp::BitXor => "^",
                BinaryOp::BitAnd => "&",
                BinaryOp::Shl => "<<",
                BinaryOp::Shr => ">>",
                BinaryOp::Add => "+",
                BinaryOp::Sub => "-",
                BinaryOp::Mul => "*",
                BinaryOp::Div => "/",
                BinaryOp::Rem => "%",
            };
            format!("{} {sym} {}", expr_label(lhs), expr_label(rhs))
        }
        ExprKind::Call { callee, args } => {
            let rendered: Vec<String> = args.iter().map(|a| expr_label(&a.value)).collect();
            format!("{}({})", expr_label(callee), rendered.join(", "))
        }
        ExprKind::Tuple(elems) => {
            let rendered: Vec<String> = elems.iter().map(expr_label).collect();
            format!("({})", rendered.join(", "))
        }
        ExprKind::Match { .. } => "match".to_string(),
        ExprKind::If { .. } => "if".to_string(),
        _ => "expr".to_string(),
    }
}

fn canonical_expr_key(expr: &Expr) -> String {
    match &unwrap_parens(expr).kind {
        ExprKind::Ident(s) => format!("id({s})"),
        ExprKind::SelfRef => "self".to_string(),
        ExprKind::Int(s) => format!("int({s})"),
        ExprKind::Float(s) => format!("flt({s})"),
        ExprKind::Str(s) => format!("str({s})"),
        ExprKind::Char(s) => format!("chr({s})"),
        ExprKind::Bool(b) => format!("bool({b})"),
        ExprKind::Field { base, field } => format!("fld({}, {field})", canonical_expr_key(base)),
        ExprKind::Index { base, index } => {
            format!(
                "idx({}, {})",
                canonical_expr_key(base),
                canonical_expr_key(index)
            )
        }
        ExprKind::Unary { op, expr } => format!("un({op:?}, {})", canonical_expr_key(expr)),
        ExprKind::Binary { op, lhs, rhs } => format!(
            "bin({op:?}, {}, {})",
            canonical_expr_key(lhs),
            canonical_expr_key(rhs)
        ),
        ExprKind::Call { callee, args } => {
            let ps: Vec<String> = args
                .iter()
                .map(|a| format!("{:?}:{}", a.name, canonical_expr_key(&a.value)))
                .collect();
            format!("call({}, [{}])", canonical_expr_key(callee), ps.join(","))
        }
        ExprKind::Tuple(elems) => {
            let ps: Vec<String> = elems.iter().map(canonical_expr_key).collect();
            format!("tup({})", ps.join(","))
        }
        other => format!("{other:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use faro_check::{check_workspace_detailed, SourceFile};
    use std::fs;
    use std::path::{Path, PathBuf};

    fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf()
    }

    fn lower_single(name: &str, src: &str) -> MirProgram {
        let checked = check_workspace_detailed(&[SourceFile {
            name: name.to_string(),
            content: src.to_string(),
        }]);
        assert!(
            checked.diagnostics.is_empty(),
            "frontend diagnostics on {name}: {:#?}",
            checked.diagnostics
        );
        lower_workspace(&checked).expect("lowering should succeed")
    }

    fn lower_spec_file(filename: &str) -> MirProgram {
        let path = repo_root().join("spec/examples/valid").join(filename);
        let src = fs::read_to_string(&path).expect("read spec file");
        lower_single(filename, &src)
    }

    fn assert_valid_cfg(func: &MirFn) {
        assert!(!func.blocks.is_empty(), "fn {} has no blocks", func.name);
        let n = func.blocks.len();
        for (idx, bb) in func.blocks.iter().enumerate() {
            assert_eq!(bb.id.0, idx, "block id mismatch in {}", func.name);
            match &bb.terminator {
                Terminator::Goto(target) => assert!(target.0 < n, "bad goto in {}", func.name),
                Terminator::Branch {
                    then_bb, else_bb, ..
                } => {
                    assert!(then_bb.0 < n, "bad then_bb in {}", func.name);
                    assert!(else_bb.0 < n, "bad else_bb in {}", func.name);
                }
                Terminator::Call {
                    next_bb,
                    unwind_fail_bb,
                    ..
                } => {
                    assert!(next_bb.0 < n, "bad next_bb in {}", func.name);
                    if let Some(u) = unwind_fail_bb {
                        assert!(u.0 < n, "bad unwind_fail_bb in {}", func.name);
                    }
                }
                Terminator::Return(_)
                | Terminator::Fail(_)
                | Terminator::Trap { .. }
                | Terminator::Unreachable => {}
            }
        }
        assert!(
            !matches!(func.blocks[0].terminator, Terminator::Unreachable),
            "entry block of {} is Unreachable",
            func.name
        );
    }

    fn has_callees(func: &MirFn, pred: impl Fn(&MirCallee) -> bool) -> bool {
        func.blocks.iter().any(|bb| {
            matches!(
                &bb.terminator,
                Terminator::Call { callee, .. } if pred(callee)
            )
        })
    }

    #[test]
    fn rejects_workspace_with_diagnostics_or_missing_types() {
        let bad = check_workspace_detailed(&[SourceFile {
            name: "bad.faro".into(),
            content: "pub fn f() -> u64 { return \"not_an_int\" }".into(),
        }]);
        assert!(!bad.diagnostics.is_empty());
        assert!(lower_workspace(&bad).is_err());

        let mut no_typed = check_workspace_detailed(&[SourceFile {
            name: "ok.faro".into(),
            content: "pub fn main() -> u64 { return 0 }".into(),
        }]);
        no_typed.typed = None;
        assert!(lower_workspace(&no_typed).is_err());
    }

    #[test]
    fn lowers_01_ledger_contract_with_old_captures_and_clauses() {
        let prog = lower_spec_file("01_ledger_contract.faro");
        let debit_id = prog
            .lookup_fn("01_ledger_contract.faro", "debit")
            .expect("debit fn");
        let debit = prog.get_fn(debit_id).unwrap();
        assert_valid_cfg(debit);
        assert!(debit.is_fallible);
        assert_eq!(debit.requires.len(), 1);
        assert_eq!(debit.ensures.len(), 2);
        assert_eq!(debit.onfails.len(), 2);
        assert_eq!(debit.old_captures.len(), 2);

        let cap_names: Vec<&str> = debit
            .old_captures
            .iter()
            .map(|c| c.slot_name.as_str())
            .collect();
        assert!(
            cap_names.iter().any(|n| n.contains("acc.balance")),
            "expected acc.balance old capture, got {cap_names:?}"
        );
        assert!(
            cap_names.iter().any(|n| n.contains("acc.updated_at")),
            "expected acc.updated_at old capture, got {cap_names:?}"
        );

        for cap in &debit.old_captures {
            let eval_fn = prog.get_fn(cap.eval_fn).unwrap();
            assert_valid_cfg(eval_fn);
            assert_eq!(eval_fn.params.len(), debit.params.len());
        }

        let ensure0 = prog.get_fn(debit.ensures[0].eval_fn).unwrap();
        assert_valid_cfg(ensure0);
        assert_eq!(ensure0.params.len(), debit.params.len() + 1);
        assert_eq!(ensure0.params.last().unwrap().name, "result");
        assert!(ensure0.blocks.iter().any(|bb| {
            bb.stmts
                .iter()
                .any(|s| matches!(s, MirStmt::Assign(_, Rvalue::ReadOld(_))))
        }));

        let onfail0 = prog.get_fn(debit.onfails[0].eval_fn).unwrap();
        assert_valid_cfg(onfail0);
        assert_eq!(onfail0.params.len(), debit.params.len() + 1);
        assert_eq!(onfail0.params.last().unwrap().name, "err");

        assert!(has_callees(debit, |c| {
            matches!(c, MirCallee::CapOp { cap_name, op_name } if cap_name == "Clock" && op_name == "now")
        }));
    }

    #[test]
    fn lowers_02_view_lexer_with_valid_cfgs() {
        let prog = lower_spec_file("02_view_lexer.faro");
        let next_id = prog.lookup_method("Lexer", "next").expect("Lexer.next");
        let next_fn = prog.get_fn(next_id).unwrap();
        assert_valid_cfg(next_fn);

        let fal_id = prog
            .lookup_fn("02_view_lexer.faro", "first_and_last")
            .expect("first_and_last");
        let fal_fn = prog.get_fn(fal_id).unwrap();
        assert_valid_cfg(fal_fn);
        assert!(has_callees(
            fal_fn,
            |c| matches!(c, MirCallee::Fn(id) if *id == next_id)
        ));
    }

    #[test]
    fn lowers_05_systems_static_ffi_statics_and_extern_call() {
        let prog = lower_spec_file("05_systems_static_ffi.faro");
        let static_names: Vec<&str> = prog.statics.iter().map(|s| s.name.as_str()).collect();
        assert!(static_names.contains(&"TICKS"));
        assert!(static_names.contains(&"BANNER"));
        assert!(static_names.contains(&"BOOT_STACK"));
        for st in &prog.statics {
            assert_valid_cfg(prog.get_fn(st.init_fn).unwrap());
        }

        let debit_ffi_id = prog
            .lookup_fn("05_systems_static_ffi.faro", "faro_ledger_debit")
            .expect("faro_ledger_debit");
        let debit_ffi = prog.get_fn(debit_ffi_id).unwrap();
        assert_valid_cfg(debit_ffi);
        assert!(has_callees(debit_ffi, |c| {
            matches!(c, MirCallee::Builtin { target, method } if target == "extern" && method == "memcmp")
        }));

        let isr_id = prog
            .lookup_fn("05_systems_static_ffi.faro", "timer_isr")
            .expect("timer_isr");
        let isr = prog.get_fn(isr_id).unwrap();
        assert_valid_cfg(isr);
        assert!(isr.blocks.iter().any(|bb| {
            bb.stmts
                .iter()
                .any(|s| matches!(s, MirStmt::Assign(_, Rvalue::ReadStatic(n)) if n == "TICKS"))
        }));
    }

    #[test]
    fn lowers_06_kernel_uart_unique_repr_c_and_cap_impl() {
        let prog = lower_spec_file("06_kernel_uart.faro");
        let ns = prog.structs.get("Ns16550").expect("Ns16550");
        assert!(ns.is_unique);
        assert!(!ns.is_repr_c);

        let regs = prog.structs.get("Ns16550Regs").expect("Ns16550Regs");
        assert!(regs.is_repr_c);

        assert!(prog
            .lookup_cap_op("Uart", "Ns16550", "write_byte")
            .is_some());

        let kmain_id = prog
            .lookup_fn("06_kernel_uart.faro", "kmain")
            .expect("kmain");
        let kmain = prog.get_fn(kmain_id).unwrap();
        assert_valid_cfg(kmain);
        assert!(has_callees(kmain, |c| {
            matches!(c, MirCallee::CapOp { cap_name, op_name } if cap_name == "Hardware" && op_name == "map")
        }));
        assert!(kmain.blocks.iter().any(|bb| {
            bb.stmts.iter().any(|s| {
                matches!(
                    s,
                    MirStmt::PushCap { cap_name, inout_place: Some(_), .. } if cap_name == "Uart"
                )
            })
        }));

        let print_id = prog
            .lookup_fn("06_kernel_uart.faro", "console_print")
            .expect("console_print");
        let print_fn = prog.get_fn(print_id).unwrap();
        assert_valid_cfg(print_fn);
        assert!(has_callees(print_fn, |c| {
            matches!(c, MirCallee::CapOp { cap_name, op_name } if cap_name == "Uart" && op_name == "write_byte")
        }));
    }

    #[test]
    fn lowers_08_ui_counter_view_lifted_closures_and_captures() {
        let prog = lower_spec_file("08_ui_counter_view.faro");
        let view_id = prog
            .lookup_fn("08_ui_counter_view.faro", "counter_view")
            .expect("counter_view");
        let view_fn = prog.get_fn(view_id).unwrap();
        assert_valid_cfg(view_fn);

        let closures: Vec<&MirFn> = prog.fns.iter().filter(|f| f.is_closure).collect();
        assert_eq!(closures.len(), 2, "expected 2 lifted closures");
        for cl in &closures {
            assert_valid_cfg(cl);
        }

        let outer_closure = closures
            .iter()
            .find(|c| {
                has_callees(c, |cal| {
                    matches!(cal, MirCallee::CapOp { cap_name, op_name } if cap_name == "Ui" && op_name == "update")
                })
            })
            .expect("outer on_click closure");
        assert_eq!(outer_closure.params.len(), 1);
        assert_eq!(outer_closure.params[0].name, "count");

        let has_capture_assign = view_fn.blocks.iter().any(|bb| {
            bb.stmts.iter().any(|s| {
                matches!(
                    s,
                    MirStmt::Assign(_, Rvalue::Closure { fn_id, captures })
                    if *fn_id == outer_closure.id && captures.len() == 1 && captures[0].0 == "count"
                )
            })
        });
        assert!(has_capture_assign, "counter_view must capture `count`");
    }

    #[test]
    fn lowers_09_verify_find_loop_invariants_decreases_and_forall() {
        let prog = lower_spec_file("09_verify_find.faro");
        let find_id = prog.lookup_fn("09_verify_find.faro", "find").expect("find");
        let find_fn = prog.get_fn(find_id).unwrap();
        assert_valid_cfg(find_fn);
        assert_eq!(find_fn.ensures.len(), 1);

        let inv_count: usize = find_fn
            .blocks
            .iter()
            .flat_map(|bb| &bb.stmts)
            .filter(|s| {
                matches!(
                    s,
                    MirStmt::ContractCheck {
                        kind: ContractKind::LoopInvariant,
                        ..
                    }
                )
            })
            .count();
        let dec_count: usize = find_fn
            .blocks
            .iter()
            .flat_map(|bb| &bb.stmts)
            .filter(|s| {
                matches!(
                    s,
                    MirStmt::ContractCheck {
                        kind: ContractKind::LoopDecreases,
                        ..
                    }
                )
            })
            .count();
        assert_eq!(inv_count, 2);
        assert_eq!(dec_count, 1);

        assert!(has_callees(find_fn, |c| {
            matches!(c, MirCallee::Builtin { target, method } if target.is_empty() && method == "forall")
        }));

        let ensure_fn = prog.get_fn(find_fn.ensures[0].eval_fn).unwrap();
        assert_valid_cfg(ensure_fn);
        assert!(has_callees(ensure_fn, |c| {
            matches!(c, MirCallee::Builtin { target, method } if target.is_empty() && method == "forall")
        }));
    }

    #[test]
    fn lowers_with_push_pop_on_normal_return_fail_break_continue() {
        let src = r#"
pub enum E { Boom }
pub cap Log {
    fn info(self, msg: str)
}
pub struct StdLog {}
impl Log for StdLog {
    fn info(self, msg: str) {}
}
pub fn test_exits(l: StdLog, mode: i64) -> i64 ! E {
    let mut i: i64 = 0
    while i < 5 {
        with { Log: l } {
            if mode == 0 { return 10 }
            if mode == 1 { fail E.Boom }
            if mode == 2 {
                i = i + 1
                continue
            }
            if mode == 3 { break }
            Log.info("ok")
        }
        i = i + 1
    }
    return i
}
"#;
        let prog = lower_single("with_exits.faro", src);
        let fn_id = prog.lookup_fn("with_exits.faro", "test_exits").unwrap();
        let f = prog.get_fn(fn_id).unwrap();
        assert_valid_cfg(f);

        let mut push_count = 0usize;
        let mut pop_before_return = false;
        let mut pop_before_fail = false;
        let mut pop_total = 0usize;
        for bb in &f.blocks {
            let pops = bb
                .stmts
                .iter()
                .filter(|s| matches!(s, MirStmt::PopCap))
                .count();
            push_count += bb
                .stmts
                .iter()
                .filter(|s| matches!(s, MirStmt::PushCap { .. }))
                .count();
            pop_total += pops;
            if matches!(bb.terminator, Terminator::Return(_)) && pops > 0 {
                pop_before_return = true;
            }
            if matches!(bb.terminator, Terminator::Fail(_)) && pops > 0 {
                pop_before_fail = true;
            }
        }
        assert_eq!(push_count, 1);
        assert!(
            pop_before_return,
            "expected PopCap on early return inside with"
        );
        assert!(pop_before_fail, "expected PopCap on fail inside with");
        assert!(
            pop_total >= 5,
            "expected PopCap on normal, return, fail, continue, and break paths; got {pop_total}"
        );
    }

    #[test]
    fn lowers_match_all_pattern_kinds() {
        let src = r#"
pub enum ErrK { Bad(i64), Empty }
pub enum Shape { Circle(i64), Point }
pub fn fallible(x: i64) -> i64 ! ErrK {
    if x < 0 { fail ErrK.Bad(x) }
    return x
}
pub fn match_all(opt: Option<i64>, s: Shape, pair: (i64, bool), k: i64) -> i64 {
    let a = match opt {
        Some(v) => v,
        None => 0,
    }
    let b = match s {
        Shape.Circle(r) => r,
        Shape.Point => 1,
    }
    let c = match pair {
        (1, true) => 10,
        _ => 20,
    }
    let d = match fallible(k) {
        Ok(v) => v,
        Err(ErrK.Bad(code)) => code,
        Err(ErrK.Empty) => -1,
    }
    return a + b + c + d
}
"#;
        let prog = lower_single("match_all.faro", src);
        let fn_id = prog.lookup_fn("match_all.faro", "match_all").unwrap();
        let f = prog.get_fn(fn_id).unwrap();
        assert_valid_cfg(f);

        let tests: Vec<&MatchTestKind> = f
            .blocks
            .iter()
            .flat_map(|bb| &bb.stmts)
            .filter_map(|s| match s {
                MirStmt::Assign(_, Rvalue::MatchTest { test, .. }) => Some(test),
                _ => None,
            })
            .collect();
        assert!(tests.iter().any(|t| matches!(t, MatchTestKind::IsSome)));
        assert!(tests.iter().any(|t| matches!(t, MatchTestKind::IsNone)));
        assert!(tests.iter().any(|t| matches!(t, MatchTestKind::IsOk)));
        assert!(tests.iter().any(|t| matches!(t, MatchTestKind::IsErr)));
        assert!(tests.iter().any(|t| matches!(
            t,
            MatchTestKind::EnumVariant {
                enum_name: Some(en),
                variant
            } if en == "Shape" && variant == "Circle"
        )));
        assert!(tests.iter().any(|t| matches!(t, MatchTestKind::Int(1))));
        assert!(tests.iter().any(|t| matches!(t, MatchTestKind::Bool(true))));
    }

    #[test]
    fn lowers_for_and_for_inout_loops() {
        let src = r#"
pub fn loops(inout xs: Vec<u32>, arr: [u32; 3]) -> u32 {
    let mut sum: u32 = 0
    for i in 0..xs.len() {
        if i < 3 {
            sum = sum + arr[i]
        }
    }
    for inout x in xs {
        if x == 0 { continue }
        if x == 1 { break }
        x = x + 10
    }
    for x in xs.as_slice() {
        sum = sum + x
    }
    return sum
}
"#;
        let prog = lower_single("for_loops.faro", src);
        let fn_id = prog.lookup_fn("for_loops.faro", "loops").unwrap();
        let f = prog.get_fn(fn_id).unwrap();
        assert_valid_cfg(f);

        let has_place_ref = f.blocks.iter().any(|bb| {
            bb.stmts
                .iter()
                .any(|s| matches!(s, MirStmt::Assign(_, Rvalue::PlaceRef { is_mut: true, .. })))
        });
        assert!(has_place_ref, "for inout must bind a mutable PlaceRef");

        let has_deref_write = f.blocks.iter().any(|bb| {
            bb.stmts.iter().any(|s| {
                matches!(
                    s,
                    MirStmt::Assign(p, _) if p.projections.contains(&Projection::Deref)
                )
            })
        });
        assert!(
            has_deref_write,
            "assigning to `x` inside `for inout` must deref PlaceRef"
        );
    }

    #[test]
    fn lowers_named_arg_reordering_in_calls_and_struct_ctors() {
        let src = r#"
pub struct Pair {
    pub first: i64,
    pub second: bool,
}
pub fn sub(a: i64, b: i64) -> i64 {
    return a - b
}
pub fn call_reordered() -> (i64, Pair) {
    let r = sub(b: 3, a: 10)
    let p = Pair(second: true, first: r)
    return (r, p)
}
"#;
        let prog = lower_single("named_args.faro", src);
        let sub_id = prog.lookup_fn("named_args.faro", "sub").unwrap();
        let fn_id = prog.lookup_fn("named_args.faro", "call_reordered").unwrap();
        let f = prog.get_fn(fn_id).unwrap();
        assert_valid_cfg(f);

        let call_args = f
            .blocks
            .iter()
            .find_map(|bb| match &bb.terminator {
                Terminator::Call {
                    callee: MirCallee::Fn(id),
                    args,
                    ..
                } if *id == sub_id => Some(args),
                _ => None,
            })
            .expect("call to sub");
        assert_eq!(call_args.len(), 2);
        assert!(
            matches!(call_args[0].operand, Operand::Const(MirConst::Int(10, _))),
            "first arg must be `a: 10`, got {:?}",
            call_args[0]
        );
        assert!(
            matches!(call_args[1].operand, Operand::Const(MirConst::Int(3, _))),
            "second arg must be `b: 3`, got {:?}",
            call_args[1]
        );

        let struct_fields = f
            .blocks
            .iter()
            .flat_map(|bb| &bb.stmts)
            .find_map(|s| match s {
                MirStmt::Assign(_, Rvalue::Struct { type_name, fields }) if type_name == "Pair" => {
                    Some(fields)
                }
                _ => None,
            })
            .expect("Pair struct ctor");
        assert_eq!(struct_fields[0].0, "first");
        assert_eq!(struct_fields[1].0, "second");
    }

    #[test]
    fn emits_discard_unique_in_reverse_order_on_fail_and_try() {
        let src = r#"
pub enum ErrA { Boom }
pub unique struct Token {
    pub id: u64,
}
impl Token {
    pub fn new(id: u64) -> Token { return Token(id: id) }
    pub fn discard(take self) {}
}
pub fn may_fail(flag: bool) -> u64 ! ErrA {
    if flag { fail ErrA.Boom }
    return 1
}
pub fn use_tokens(flag1: bool, flag2: bool) -> () ! ErrA {
    let t1 = Token.new(1)
    let t2 = Token.new(2)
    if flag1 {
        fail ErrA.Boom
    }
    t2.discard()
    let _x = may_fail(flag2)?
    t1.discard()
}
"#;
        let prog = lower_single("unique_discard.faro", src);
        let tok_def = prog.structs.get("Token").expect("Token struct");
        assert!(tok_def.is_unique);
        assert!(tok_def.discard_fn.is_some());

        let fn_id = prog.lookup_fn("unique_discard.faro", "use_tokens").unwrap();
        let f = prog.get_fn(fn_id).unwrap();
        assert_valid_cfg(f);

        let t1_id = f
            .locals
            .iter()
            .find(|l| l.name.as_deref() == Some("t1"))
            .unwrap()
            .id;
        let t2_id = f
            .locals
            .iter()
            .find(|l| l.name.as_deref() == Some("t2"))
            .unwrap()
            .id;

        let fail_blocks: Vec<&crate::ir::BasicBlock> = f
            .blocks
            .iter()
            .filter(|bb| matches!(bb.terminator, Terminator::Fail(_)))
            .collect();
        assert_eq!(
            fail_blocks.len(),
            2,
            "expected 2 fail blocks (explicit fail + ? unwind)"
        );

        let two_discards = fail_blocks.iter().find(|bb| {
            let ds: Vec<_> = bb
                .stmts
                .iter()
                .filter_map(|s| match s {
                    MirStmt::DiscardUnique { local, .. } => Some(*local),
                    _ => None,
                })
                .collect();
            ds == vec![t2_id, t1_id]
        });
        assert!(
            two_discards.is_some(),
            "expected explicit fail to discard [t2, t1] in reverse order"
        );

        let one_discard = fail_blocks.iter().find(|bb| {
            let ds: Vec<_> = bb
                .stmts
                .iter()
                .filter_map(|s| match s {
                    MirStmt::DiscardUnique { local, .. } => Some(*local),
                    _ => None,
                })
                .collect();
            ds == vec![t1_id]
        });
        assert!(
            one_discard.is_some(),
            "expected `?` unwind after `t2.discard()` to discard only [t1]"
        );
    }

    #[test]
    fn lowers_struct_invariants_mod_fns_consts_and_tests() {
        let src = r#"
mod helpers {
    pub fn double(x: u64) -> u64 { return x * 2 }
}
pub const BASE: u64 = 10
pub struct Positive {
    pub val: u64,
    invariant val > 0
}
impl Positive {
    pub fn bump(inout self) {
        self.val = self.val + 1
    }
}
@test
fn check_positive() {
    let mut p = Positive(val: BASE)
    p.bump()
    let d = helpers.double(p.val)
    assert(d > 0)
}
pub fn main() -> u64 { return 0 }
"#;
        let prog = lower_single("extras.faro", src);
        assert!(prog.consts.contains_key("BASE"));
        assert!(prog.entry_main.is_some());
        assert_eq!(prog.tests.len(), 1);

        let pos = prog.structs.get("Positive").expect("Positive");
        assert_eq!(pos.invariants.len(), 1);
        let inv_fn = prog.get_fn(pos.invariants[0].eval_fn).unwrap();
        assert_valid_cfg(inv_fn);
        assert_eq!(inv_fn.params.len(), 1);
        assert_eq!(inv_fn.params[0].name, "self");
        assert!(inv_fn.blocks.iter().any(|bb| {
            bb.stmts.iter().any(|s| {
                matches!(
                    s,
                    MirStmt::Assign(_, Rvalue::Binary(_, Operand::Copy(p), _))
                    if p.projections == vec![Projection::Field("val".into())]
                )
            })
        }));

        let bump_id = prog.lookup_method("Positive", "bump").unwrap();
        let bump_fn = prog.get_fn(bump_id).unwrap();
        assert!(bump_fn.blocks.iter().any(|bb| {
            bb.stmts
                .iter()
                .any(|s| matches!(s, MirStmt::InvariantCheck { type_name, .. } if type_name == "Positive"))
        }));

        let test_fn = prog.get_fn(prog.tests[0]).unwrap();
        assert_valid_cfg(test_fn);
        assert!(test_fn.blocks.iter().any(|bb| {
            bb.stmts
                .iter()
                .any(|s| matches!(s, MirStmt::InvariantCheck { type_name, .. } if type_name == "Positive"))
        }));
    }

    #[test]
    fn lowers_all_fifteen_phase0a_reference_programs() {
        let dir = repo_root().join("bench/phase0a/references/faro");
        if !dir.exists() {
            return;
        }
        let mut entries: Vec<_> = fs::read_dir(&dir)
            .expect("read phase0a dir")
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("faro"))
            .collect();
        entries.sort_by_key(|e| e.file_name());
        assert_eq!(entries.len(), 15, "expected 15 phase0a reference programs");

        for entry in entries {
            let fname = entry.file_name().to_string_lossy().into_owned();
            let src = fs::read_to_string(entry.path()).expect("read ref file");
            let prog = lower_single(&fname, &src);
            for func in &prog.fns {
                assert_valid_cfg(func);
            }
            if fname == "g01_directed_weighted_graph.faro" {
                let add_edge_id = prog.lookup_fn(&fname, "add_edge").unwrap();
                let add_edge = prog.get_fn(add_edge_id).unwrap();
                // `node.edges.push(...)` must deref MutRef<GraphNode> before `.edges`!
                let has_deref_edges_push = add_edge.blocks.iter().any(|bb| {
                    matches!(
                        &bb.terminator,
                        Terminator::Call {
                            callee: MirCallee::Builtin { target, method },
                            args,
                            ..
                        } if target == "Vec" && method == "push"
                            && args.first().and_then(|a| a.inout_place.as_ref()).is_some_and(|p| {
                                p.projections == vec![Projection::Deref, Projection::Field("edges".into())]
                            })
                    )
                });
                assert!(
                    has_deref_edges_push,
                    "expected `node.edges.push(...)` to deref MutRef<GraphNode>"
                );
            }
        }
    }

    #[test]
    fn lowers_short_circuit_static_mut_self_capture_and_with_discard_order() {
        let src = r#"
pub enum E { Boom }
pub cap Log {
    fn info(self, msg: str)
}
pub struct StdLog {}
impl Log for StdLog {
    fn info(self, msg: str) {}
}
pub unique struct Guard {
    pub id: u64,
}
impl Guard {
    pub fn new(id: u64) -> Guard { return Guard(id: id) }
    pub fn discard(take self) uses [Log] {
        Log.info("discard")
    }
}
static mut FLAG: bool = false
pub struct Counter {
    pub base: i64,
}
impl Counter {
    pub fn make_adder(self) -> (fn(i64) -> i64) {
        return |x| self.base + x
    }
}
pub fn short_circuit(a: bool, b: bool) -> bool uses [Global, RawMem] {
    unsafe { FLAG = a && b }
    return a || b
}
pub fn discard_under_with(l: StdLog) -> () ! E {
    with { Log: l } {
        let _g = Guard.new(1)
        fail E.Boom
    }
}
"#;
        let prog = lower_single("more.faro", src);

        let sc_id = prog.lookup_fn("more.faro", "short_circuit").unwrap();
        let sc = prog.get_fn(sc_id).unwrap();
        assert_valid_cfg(sc);
        assert!(sc.blocks.iter().any(|bb| {
            bb.stmts
                .iter()
                .any(|s| matches!(s, MirStmt::WriteStatic { name, .. } if name == "FLAG"))
        }));

        let adder_id = prog.lookup_method("Counter", "make_adder").unwrap();
        let adder = prog.get_fn(adder_id).unwrap();
        assert_valid_cfg(adder);
        let self_closure = prog
            .fns
            .iter()
            .find(|f| f.is_closure && f.params.iter().any(|p| p.name == "self"))
            .expect("closure capturing self");
        assert_eq!(self_closure.params[0].name, "self");
        assert_eq!(self_closure.params[1].name, "x");

        let dw_id = prog.lookup_fn("more.faro", "discard_under_with").unwrap();
        let dw = prog.get_fn(dw_id).unwrap();
        assert_valid_cfg(dw);
        let fail_bb = dw
            .blocks
            .iter()
            .find(|bb| matches!(bb.terminator, Terminator::Fail(_)))
            .expect("fail bb");
        let discard_pos = fail_bb
            .stmts
            .iter()
            .position(|s| matches!(s, MirStmt::DiscardUnique { .. }))
            .expect("DiscardUnique");
        let pop_pos = fail_bb
            .stmts
            .iter()
            .position(|s| matches!(s, MirStmt::PopCap))
            .expect("PopCap");
        assert!(
            discard_pos < pop_pos,
            "DiscardUnique must run before PopCap for `unique` declared inside `with`"
        );
    }

    #[test]
    fn regression_unique_try_sibling_arg_if_and_match_ownership() {
        let src = r#"
pub enum ErrA { Boom }
pub unique struct Tok {
    pub id: u64,
}
impl Tok {
    pub fn new(id: u64) -> Tok { return Tok(id: id) }
    pub fn discard(take self) {}
}
pub fn open_fallible(ok: bool) -> Tok ! ErrA {
    if !ok { fail ErrA.Boom }
    return Tok.new(1)
}
pub fn may_fail(ok: bool) -> u64 ! ErrA {
    if !ok { fail ErrA.Boom }
    return 7
}
pub fn take_two(take t: Tok, n: u64) {
    t.discard()
}
pub fn test_direct_try_no_uninit_discard(ok: bool) -> () ! ErrA {
    let t = open_fallible(ok)?
    t.discard()
}
pub fn test_sibling_arg_discarded_on_unwind(ok: bool) -> () ! ErrA {
    let t1 = Tok.new(1)
    take_two(t1, may_fail(ok)?)
}
pub fn test_if_moves_unique_without_double_discard(c: bool, ok: bool) -> () ! ErrA {
    let u1 = Tok.new(1)
    let r = if c { u1 } else { u1.discard(); Tok.new(2) }
    let _n = may_fail(ok)?
    r.discard()
}
"#;
        let prog = lower_single("uniq_reg.faro", src);

        // 1. open_fallible(ok)? must NOT discard uninitialized `dst` on fail_bb.
        let dt_id = prog
            .lookup_fn("uniq_reg.faro", "test_direct_try_no_uninit_discard")
            .unwrap();
        let dt = prog.get_fn(dt_id).unwrap();
        assert_valid_cfg(dt);
        let dt_fail_bb = dt
            .blocks
            .iter()
            .find(|bb| matches!(bb.terminator, Terminator::Fail(_)))
            .expect("fail bb");
        assert!(
            !dt_fail_bb
                .stmts
                .iter()
                .any(|s| matches!(s, MirStmt::DiscardUnique { .. })),
            "uninitialized direct_try dst must NOT be discarded on fail_bb"
        );

        // 2. take_two(t1, may_fail(ok)?) must discard t1 on may_fail's fail_bb!
        let sib_id = prog
            .lookup_fn("uniq_reg.faro", "test_sibling_arg_discarded_on_unwind")
            .unwrap();
        let sib = prog.get_fn(sib_id).unwrap();
        assert_valid_cfg(sib);
        let t1_local = sib
            .locals
            .iter()
            .find(|l| l.name.as_deref() == Some("t1"))
            .unwrap()
            .id;
        let sib_fail_bb = sib
            .blocks
            .iter()
            .find(|bb| matches!(bb.terminator, Terminator::Fail(_)))
            .expect("sib fail bb");
        assert!(
            sib_fail_bb
                .stmts
                .iter()
                .any(|s| matches!(s, MirStmt::DiscardUnique { local, .. } if *local == t1_local)),
            "sibling unique arg `t1` must be discarded when later arg `?`-unwinds"
        );

        // 3. `let r = if c { u1 } else { u2 }; may_fail()?; r.discard()` must discard ONLY `r` (not `u1`/`u2` or `res_place`).
        let if_id = prog
            .lookup_fn(
                "uniq_reg.faro",
                "test_if_moves_unique_without_double_discard",
            )
            .unwrap();
        let if_fn = prog.get_fn(if_id).unwrap();
        assert_valid_cfg(if_fn);
        let r_local = if_fn
            .locals
            .iter()
            .find(|l| l.name.as_deref() == Some("r"))
            .unwrap()
            .id;
        let if_fail_bb = if_fn
            .blocks
            .iter()
            .find(|bb| matches!(bb.terminator, Terminator::Fail(_)))
            .expect("if fail bb");
        let discards: Vec<LocalId> = if_fail_bb
            .stmts
            .iter()
            .filter_map(|s| match s {
                MirStmt::DiscardUnique { local, .. } => Some(*local),
                _ => None,
            })
            .collect();
        assert_eq!(
            discards,
            vec![r_local],
            "expected only `r` to be discarded after if-move, got {discards:?}"
        );
    }

    #[test]
    fn regression_while_true_break_in_let_match_and_multi_with_unwind() {
        let src = r#"
pub enum E { Boom }
pub cap A { fn ping(self) }
pub cap B { fn pong(self) }
pub struct ImplA {}
impl A for ImplA { fn ping(self) {} }
pub struct ImplB {}
impl B for ImplB { fn pong(self) {} }

pub fn make_b(ok: bool) -> ImplB ! E {
    if !ok { fail E.Boom }
    return ImplB()
}
pub fn loop_break_in_let(opt: Option<i64>) -> i64 {
    let mut acc: i64 = 0
    while true {
        let x = match opt {
            Some(v) => v,
            None => break,
        }
        acc = acc + x
    }
    return acc
}
pub fn multi_with_unwind(a: ImplA, ok: bool) -> () ! E {
    with { A: a, B: make_b(ok)? } {
        A.ping()
        B.pong()
    }
}
"#;
        let prog = lower_single("while_with_reg.faro", src);

        let lb_id = prog
            .lookup_fn("while_with_reg.faro", "loop_break_in_let")
            .unwrap();
        let lb = prog.get_fn(lb_id).unwrap();
        assert_valid_cfg(lb);
        assert!(
            lb.blocks
                .iter()
                .any(|bb| matches!(bb.terminator, Terminator::Return(_))),
            "while true with break inside `let x = match ...` must reach `return acc`"
        );

        let mw_id = prog
            .lookup_fn("while_with_reg.faro", "multi_with_unwind")
            .unwrap();
        let mw = prog.get_fn(mw_id).unwrap();
        assert_valid_cfg(mw);
        let fail_bb = mw
            .blocks
            .iter()
            .find(|bb| matches!(bb.terminator, Terminator::Fail(_)))
            .expect("multi_with fail bb");
        assert!(
            fail_bb.stmts.iter().any(|s| matches!(s, MirStmt::PopCap)),
            "expected PopCap for cap `A` when `make_b(ok)?` unwinds"
        );
    }

    #[test]
    fn regression_closure_inout_invariant_static_mut_expected_ty_and_option() {
        let src = r#"
static mut BOOT_STACK: [u8; 4] = [0; 4]
static mut COUNTER: u64 = 0

pub struct NonEmpty {
    pub items: Vec<i64>,
    invariant forall(0..items.len(), |i| items[i] > 0)
}
pub unique struct UBox { pub id: u64 }
impl UBox { pub fn discard(take self) {} }
pub fn check_u(u: UBox) {}
pub fn run_cb(f: fn()) { f() }
pub fn inc(inout x: u64) { x = x + 1 }
pub fn test_closure_inout_and_unique_borrow() {
    let mut count: i64 = 0
    run_cb(|| { count = count + 1 })
    let u = UBox(id: 1)
    run_cb(|| check_u(u))
    u.discard()
}
pub fn test_static_mut_compound() uses [Global, RawMem] {
    unsafe {
        BOOT_STACK[0] = 42
        inc(inout COUNTER)
    }
}
pub fn test_if_u8_and_option(c: bool, x: u8, opt: Option<u8>) -> bool {
    let a = Option.Some(x)
    let b: Option<u8> = Option.None
    let matched = match opt {
        Option.Some(v) => v == 1,
        Option.None => false,
        _ => false,
    }
    let _ = (a, b, matched)
    return (if c { 1 } else { 2 }) == x
}
"#;
        let prog = lower_single("all_other_reg.faro", src);

        // 1. Invariant closure with bare field `items` -> `self.items`.
        let ne = prog.structs.get("NonEmpty").expect("NonEmpty");
        assert_eq!(ne.invariants.len(), 1);
        let inv_closure = prog
            .fns
            .iter()
            .find(|f| f.is_closure && f.params.iter().any(|p| p.name == "self"))
            .expect("invariant closure capturing self");
        assert_valid_cfg(inv_closure);

        // 2. Closure mutating `count` captures `MutRef<i64>` via `PlaceRef` + `auto_deref`.
        let cl_fn = prog
            .fns
            .iter()
            .find(|f| f.is_closure && f.params.iter().any(|p| p.name == "count"))
            .expect("closure capturing count");
        assert_valid_cfg(cl_fn);
        assert!(
            matches!(&cl_fn.params[0].ty, Ty::Named { name, .. } if name == "MutRef"),
            "mutated capture must have MutRef type, got {:?}",
            cl_fn.params[0].ty
        );
        let caller = prog
            .get_fn(
                prog.lookup_fn("all_other_reg.faro", "test_closure_inout_and_unique_borrow")
                    .unwrap(),
            )
            .unwrap();
        assert!(caller.blocks.iter().any(|bb| {
            bb.stmts
                .iter()
                .any(|s| matches!(s, MirStmt::Assign(_, Rvalue::PlaceRef { is_mut: true, .. })))
        }));
        let u_borrow_cl = prog
            .fns
            .iter()
            .find(|f| f.is_closure && f.params.iter().any(|p| p.name == "u"))
            .expect("closure borrowing unique u");
        assert_eq!(
            u_borrow_cl.params[0].mode,
            faro_syntax::ast::ParamMode::Borrow
        );
        assert!(!u_borrow_cl.locals[u_borrow_cl.params[0].local.0].is_unique);

        // 3. `BOOT_STACK[0] = 42` and `inc(inout COUNTER)` emit WriteStatic.
        let sm_fn = prog
            .get_fn(
                prog.lookup_fn("all_other_reg.faro", "test_static_mut_compound")
                    .unwrap(),
            )
            .unwrap();
        assert_valid_cfg(sm_fn);
        let writes: Vec<&str> = sm_fn
            .blocks
            .iter()
            .flat_map(|bb| &bb.stmts)
            .filter_map(|s| match s {
                MirStmt::WriteStatic { name, .. } => Some(name.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            writes.contains(&"BOOT_STACK"),
            "expected WriteStatic BOOT_STACK, got {writes:?}"
        );
        assert!(
            writes.contains(&"COUNTER"),
            "expected WriteStatic COUNTER, got {writes:?}"
        );

        // 4. `if c { 1 } else { 2 } == x` types `1` and `2` as `u8`, and `Option.Some`/`Option.None` lower to WrapOption/IsSome/IsNone.
        let opt_fn = prog
            .get_fn(
                prog.lookup_fn("all_other_reg.faro", "test_if_u8_and_option")
                    .unwrap(),
            )
            .unwrap();
        assert_valid_cfg(opt_fn);
        let has_u8_1 = opt_fn.blocks.iter().any(|bb| {
            bb.stmts.iter().any(|s| {
                matches!(
                    s,
                    MirStmt::Assign(
                        _,
                        Rvalue::Use(Operand::Const(MirConst::Int(1, Ty::Prim(PrimTy::U8))))
                    )
                )
            })
        });
        assert!(
            has_u8_1,
            "expected `1` inside `if c {{ 1 }} else {{ 2 }} == x` to be typed as u8"
        );

        let has_wrap_some = opt_fn.blocks.iter().any(|bb| {
            bb.stmts
                .iter()
                .any(|s| matches!(s, MirStmt::Assign(_, Rvalue::WrapOption(Some(_)))))
        });
        let has_wrap_none = opt_fn.blocks.iter().any(|bb| {
            bb.stmts
                .iter()
                .any(|s| matches!(s, MirStmt::Assign(_, Rvalue::WrapOption(None))))
        });
        let has_is_some = opt_fn.blocks.iter().any(|bb| {
            bb.stmts.iter().any(|s| {
                matches!(
                    s,
                    MirStmt::Assign(
                        _,
                        Rvalue::MatchTest {
                            test: MatchTestKind::IsSome,
                            ..
                        }
                    )
                )
            })
        });
        let has_is_none = opt_fn.blocks.iter().any(|bb| {
            bb.stmts.iter().any(|s| {
                matches!(
                    s,
                    MirStmt::Assign(
                        _,
                        Rvalue::MatchTest {
                            test: MatchTestKind::IsNone,
                            ..
                        }
                    )
                )
            })
        });
        assert!(has_wrap_some && has_wrap_none && has_is_some && has_is_none);
    }

    #[test]
    fn unique_nonconsuming_enum_match_and_assign_target_try_unwind() {
        let src = r#"
pub enum MyErr { Fail }

pub unique struct UTok {
    pub id: i64,
}
impl UTok {
    pub fn new(id: i64) -> UTok { return UTok(id: id) }
    pub fn discard(take self) { let _ = self.id }
}

pub enum UChoice {
    Int(i64),
    Tok(UTok),
}
impl UChoice {
    pub fn consume(take self) {
        match self {
            UChoice.Int(n) => { let _ = n },
            UChoice.Tok(t) => t.discard(),
        }
    }
}

pub fn step_idx(ok: bool) -> usize ! MyErr {
    if !ok { fail MyErr.Fail }
    return 0
}

pub fn test_match_non_unique_arm_then_try(ok: bool) -> i64 ! MyErr {
    let x = UChoice.Tok(UTok.new(1))
    match x {
        UChoice.Int(n) => { let _ = n },
        UChoice.Tok(_) => {},
    }
    let _ = step_idx(ok)?
    x.consume()
    return 1
}

pub fn test_assign_rhs_before_target_try(ok: bool) -> [UTok; 2] ! MyErr {
    let mut arr = [UTok.new(10), UTok.new(20)]
    let t = UTok.new(30)
    arr[step_idx(ok)?] = t
    return arr
}

static mut LOOP_ARR: [i64; 2] = [1, 2]

pub fn test_for_inout_static_mut_early_return(flag: bool) -> i64 uses [Global, RawMem] {
    unsafe {
        for inout x in LOOP_ARR {
            x = x + 1
            if flag {
                return x
            }
        }
    }
    return 0
}
"#;
        let prog = lower_single("rereview_reg.faro", src);

        // 1. Matching `UChoice` on non-unique payload (`Int(n)`) and `_` (`Tok(_)`) does not
        //    falsely consume `x`, so `x` gets `DiscardUnique` on `step_fail(ok)?`.
        let match_fn = prog
            .get_fn(
                prog.lookup_fn("rereview_reg.faro", "test_match_non_unique_arm_then_try")
                    .unwrap(),
            )
            .unwrap();
        assert_valid_cfg(match_fn);
        let x_local = match_fn
            .locals
            .iter()
            .find(|l| l.name.as_deref() == Some("x"))
            .expect("local x")
            .id;
        let x_discarded_on_fail = match_fn.blocks.iter().any(|bb| {
            matches!(bb.terminator, Terminator::Fail(_))
                && bb
                    .stmts
                    .iter()
                    .any(|s| matches!(s, MirStmt::DiscardUnique { local, .. } if *local == x_local))
        });
        assert!(
            x_discarded_on_fail,
            "expected `x` to remain live across non-consuming match and get DiscardUnique on `?`"
        );

        // 2. `arr[step_fail(ok)? as usize] = t` evaluates `t` before `step_fail(ok)?`, so `t` stays
        //    live during target index evaluation and gets `DiscardUnique` on unwind.
        let assign_fn = prog
            .get_fn(
                prog.lookup_fn("rereview_reg.faro", "test_assign_rhs_before_target_try")
                    .unwrap(),
            )
            .unwrap();
        assert_valid_cfg(assign_fn);
        let t_local = assign_fn
            .locals
            .iter()
            .find(|l| l.name.as_deref() == Some("t"))
            .expect("local t")
            .id;
        let t_discarded_on_fail = assign_fn.blocks.iter().any(|bb| {
            matches!(bb.terminator, Terminator::Fail(_))
                && bb
                    .stmts
                    .iter()
                    .any(|s| matches!(s, MirStmt::DiscardUnique { local, .. } if *local == t_local))
        });
        assert!(
            t_discarded_on_fail,
            "expected RHS `t` to receive DiscardUnique when target index `?` unwinds"
        );

        // 3. `for inout x in LOOP_ARR` with early `return` flushes `WriteStatic { name: "LOOP_ARR" }`
        //    on the return block as well as on normal exit.
        let for_fn = prog
            .get_fn(
                prog.lookup_fn(
                    "rereview_reg.faro",
                    "test_for_inout_static_mut_early_return",
                )
                .unwrap(),
            )
            .unwrap();
        assert_valid_cfg(for_fn);
        let return_writes_static = for_fn.blocks.iter().any(|bb| {
            matches!(bb.terminator, Terminator::Return(_))
                && bb
                    .stmts
                    .iter()
                    .any(|s| matches!(s, MirStmt::WriteStatic { name, .. } if name == "LOOP_ARR"))
        });
        assert!(
            return_writes_static,
            "expected early return inside `for inout LOOP_ARR` to emit WriteStatic"
        );
    }

    #[test]
    fn regression_sp2_plan3_whole_branch_review_lowering_fixes() {
        // 1. Private `fn main()` must NOT set `program.entry_main`.
        let priv_main_prog = lower_single(
            "priv_main.faro",
            r#"
fn main() -> u64 { return 0 }
"#,
        );
        assert_eq!(priv_main_prog.entry_main, None);

        // `pub fn main()` sets `entry_main`, and a private `mod` `fn main()` does not overwrite it.
        let pub_main_prog = lower_single(
            "pub_main.faro",
            r#"
pub fn main() -> u64 { return 1 }
mod helper {
    fn main() -> u64 { return 2 }
}
"#,
        );
        assert_eq!(
            pub_main_prog.entry_main,
            pub_main_prog.lookup_fn("pub_main.faro", "main")
        );

        let src = r#"
pub enum RegErr {
    Boom,
}
pub cap Log {
    fn record(id: u64)
}
pub unique struct Token {
    pub id: u64,
}
impl Token {
    pub fn discard(take self) uses [Log] {
        Log.record(self.id)
    }
}
pub struct PubPos {
    pub v: i64,
    invariant v > 0
}
struct PrivPos {
    v: i64,
    invariant v > 0
}
pub unique struct UniquePos {
    pub v: i64,
    invariant v > 0
}
impl UniquePos {
    pub fn discard(take self) {}
}

mod inline_helpers {
    pub fn bump(inout x: u64) {
        x = x + 1
    }
}

fn open_tok() -> Token ! RegErr {
    return Token(id: 1)
}

fn step_fail() -> u64 ! RegErr {
    fail RegErr.Boom
}

pub fn take_named(keep: u64, inout acc: u64) -> u64 {
    acc = acc + keep
    return acc
}

pub fn bump_fn(inout x: u64) -> u64 {
    x = x + 1
    return x
}

// Critical #1a: `_` arm keeps `scrut_place` live across `fail` so `DiscardUnique` is emitted.
pub fn match_wildcard_fail(take pair: (bool, Token)) -> u64 ! RegErr uses [Log] {
    return match pair {
        (true, t) => {
            t.discard()
            1
        },
        _ => fail RegErr.Boom,
    }
}

// Critical #1b: `let r = open_tok(); let u = r?;` moves `r` so only `u` gets `DiscardUnique` on `fail`.
pub fn try_result_moves_r() -> u64 ! RegErr uses [Log] {
    let r = open_tok()
    let u = r?
    let _x = step_fail()?
    u.discard()
    return 0
}

// Critical #2: Exit invariant checks on `fail` / `?` for `inout` and live `take` params (and skipped if moved).
pub fn fail_checks_inout_and_live_take(inout p: PubPos, take up: UniquePos) -> u64 ! RegErr {
    fail RegErr.Boom
}

pub fn try_checks_inout_and_skips_moved_take(inout p: PubPos, take up: UniquePos) -> u64 ! RegErr {
    up.discard()
    return step_fail()?
}

pub fn make_structs() -> (PubPos, PrivPos) {
    return (PubPos(v: 1), PrivPos(v: 1))
}

// Critical #3: Generic `let` annotation & generic higher-order closure with `unique` return.
pub fn make_vec<T>() -> Vec<T> uses [Alloc] {
    let v: Vec<T> = Vec.new()
    return v
}

pub fn make_via<T>(f: fn() -> T) -> T {
    return f()
}

pub fn call_generic_closure() -> Token {
    return make_via(|| Token(id: 99))
}

// Important #2: Named arg matching, inline mod fn, and local `Ty::Fn` inside closure capture analysis.
pub fn closure_capture_cases() -> u64 {
    let mut c1: u64 = 10
    let mut c2: u64 = 20
    let mut c3: u64 = 30
    let cb = bump_fn
    let f = || {
        let a = take_named(acc: inout c1, keep: 7)
        inline_helpers.bump(inout c2)
        return a + cb(inout c3)
    }
    return f() + c1 + c2 + c3
}

// Important #3: LoopDecreases has explicit `loop_header: Some(header_bb)`.
pub fn loop_with_decreases(n_in: i64) -> i64 {
    let mut n: i64 = n_in
    while n > 0
        invariant n >= 0
        decreases n
    {
        n = n - 1
    }
    return n
}
"#;
        let prog = lower_single("sp2_plan3_reg.faro", src);

        // Important #1: `MirStructDef.is_pub` populated accurately and `is_ctor` set cleanly.
        assert!(prog.structs.get("PubPos").unwrap().is_pub);
        assert!(!prog.structs.get("PrivPos").unwrap().is_pub);
        let mk_fn = prog
            .get_fn(
                prog.lookup_fn("sp2_plan3_reg.faro", "make_structs")
                    .unwrap(),
            )
            .unwrap();
        let ctor_checks: Vec<_> = mk_fn
            .blocks
            .iter()
            .flat_map(|b| &b.stmts)
            .filter_map(|s| match s {
                MirStmt::InvariantCheck {
                    type_name, is_ctor, ..
                } => Some((type_name.as_str(), *is_ctor)),
                _ => None,
            })
            .collect();
        assert_eq!(ctor_checks, vec![("PubPos", true), ("PrivPos", true)]);

        // Critical #1a: `match_wildcard_fail` emits `DiscardUnique` in `Terminator::Fail` block.
        let mwf = prog
            .get_fn(
                prog.lookup_fn("sp2_plan3_reg.faro", "match_wildcard_fail")
                    .unwrap(),
            )
            .unwrap();
        assert_valid_cfg(mwf);
        assert!(
            mwf.blocks.iter().any(|bb| {
                matches!(bb.terminator, Terminator::Fail(_))
                    && bb
                        .stmts
                        .iter()
                        .any(|s| matches!(s, MirStmt::DiscardUnique { .. }))
            }),
            "wildcard `_` arm exiting via `fail` must emit DiscardUnique on unique scrutinee"
        );

        // Critical #1b: `try_result_moves_r` moves `r` so unwind only discards `u` (not `r`).
        let trm = prog
            .get_fn(
                prog.lookup_fn("sp2_plan3_reg.faro", "try_result_moves_r")
                    .unwrap(),
            )
            .unwrap();
        assert_valid_cfg(trm);
        let r_local = trm
            .locals
            .iter()
            .find(|l| l.name.as_deref() == Some("r"))
            .expect("local r")
            .id;
        let discards_r = trm.blocks.iter().any(|bb| {
            bb.stmts
                .iter()
                .any(|s| matches!(s, MirStmt::DiscardUnique { local, .. } if *local == r_local))
        });
        assert!(
            !discards_r,
            "`let u = r?` must move `r` out of live_uniques without emitting DiscardUnique on `r`"
        );

        // Critical #2: `fail` emits exit `InvariantCheck` (`is_ctor: false`) before `DiscardUnique`.
        let f_inv = prog
            .get_fn(
                prog.lookup_fn("sp2_plan3_reg.faro", "fail_checks_inout_and_live_take")
                    .unwrap(),
            )
            .unwrap();
        assert_valid_cfg(f_inv);
        let fail_bb = f_inv
            .blocks
            .iter()
            .find(|bb| matches!(bb.terminator, Terminator::Fail(_)))
            .expect("fail bb");
        let inv_pos: Vec<(&str, bool)> = fail_bb
            .stmts
            .iter()
            .filter_map(|s| match s {
                MirStmt::InvariantCheck {
                    type_name, is_ctor, ..
                } => Some((type_name.as_str(), *is_ctor)),
                _ => None,
            })
            .collect();
        assert_eq!(inv_pos, vec![("PubPos", false), ("UniquePos", false)]);
        let last_inv_idx = fail_bb
            .stmts
            .iter()
            .rposition(|s| matches!(s, MirStmt::InvariantCheck { .. }))
            .unwrap();
        let first_discard_idx = fail_bb
            .stmts
            .iter()
            .position(|s| matches!(s, MirStmt::DiscardUnique { .. }))
            .unwrap();
        assert!(
            last_inv_idx < first_discard_idx,
            "exit InvariantCheck must run before DiscardUnique zeroes live take params"
        );

        // When `up` was moved out via `up.discard()`, `?` fail block checks only `PubPos`, not `UniquePos`.
        let t_inv = prog
            .get_fn(
                prog.lookup_fn(
                    "sp2_plan3_reg.faro",
                    "try_checks_inout_and_skips_moved_take",
                )
                .unwrap(),
            )
            .unwrap();
        assert_valid_cfg(t_inv);
        let try_fail_inv: Vec<&str> = t_inv
            .blocks
            .iter()
            .filter(|bb| matches!(bb.terminator, Terminator::Fail(_)))
            .flat_map(|bb| &bb.stmts)
            .filter_map(|s| match s {
                MirStmt::InvariantCheck {
                    type_name,
                    is_ctor: false,
                    ..
                } => Some(type_name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(try_fail_inv, vec!["PubPos"]);

        // Critical #3a: `make_vec<T>` resolves `let v: Vec<T>` with `TypeParam("T")`, not `Ty::Error`.
        let mv = prog
            .get_fn(prog.lookup_fn("sp2_plan3_reg.faro", "make_vec").unwrap())
            .unwrap();
        let v_local = mv
            .locals
            .iter()
            .find(|l| l.name.as_deref() == Some("v"))
            .expect("local v");
        assert_eq!(
            v_local.ty,
            Ty::Named {
                name: "Vec".into(),
                args: vec![Ty::TypeParam("T".into())],
            }
        );

        // Critical #3b: Closure passed to `make_via(|| Token(id: 99))` gets concrete `ret_ty = Token`.
        let cgc = prog
            .get_fn(
                prog.lookup_fn("sp2_plan3_reg.faro", "call_generic_closure")
                    .unwrap(),
            )
            .unwrap();
        let closure_id = cgc
            .blocks
            .iter()
            .flat_map(|bb| &bb.stmts)
            .find_map(|s| match s {
                MirStmt::Assign(_, Rvalue::Closure { fn_id, .. }) => Some(*fn_id),
                _ => None,
            })
            .expect("closure fn_id");
        let closure_fn = prog.get_fn(closure_id).unwrap();
        assert_eq!(
            closure_fn.ret_ty,
            Ty::Named {
                name: "Token".into(),
                args: vec![]
            }
        );

        // Important #2: Closure captures `c1` (named arg), `c2` (inline mod fn), `c3` (local Ty::Fn) as `MutRef`.
        let ccc = prog
            .get_fn(
                prog.lookup_fn("sp2_plan3_reg.faro", "closure_capture_cases")
                    .unwrap(),
            )
            .unwrap();
        let cap_closure_id = ccc
            .blocks
            .iter()
            .flat_map(|bb| &bb.stmts)
            .filter_map(|s| match s {
                MirStmt::Assign(_, Rvalue::Closure { fn_id, .. }) => Some(*fn_id),
                _ => None,
            })
            .next_back()
            .expect("inner closure fn_id");
        let cap_closure_fn = prog.get_fn(cap_closure_id).unwrap();
        let cap_names: Vec<(&str, &Ty)> = cap_closure_fn
            .params
            .iter()
            .map(|p| (p.name.as_str(), &p.ty))
            .collect();
        for expected_cap in ["c1", "c2", "c3"] {
            assert!(
                cap_names.iter().any(|(n, ty)| {
                    *n == expected_cap && matches!(ty, Ty::Named { name, .. } if name == "MutRef")
                }),
                "expected `{expected_cap}` to be captured as MutRef, got {cap_names:?}"
            );
        }

        // Important #3: LoopDecreases carries explicit `loop_header: Some(header_bb)`.
        let lwd = prog
            .get_fn(
                prog.lookup_fn("sp2_plan3_reg.faro", "loop_with_decreases")
                    .unwrap(),
            )
            .unwrap();
        let mut saw_inv = false;
        let mut saw_dec = false;
        for bb in &lwd.blocks {
            for s in &bb.stmts {
                if let MirStmt::ContractCheck {
                    kind, loop_header, ..
                } = s
                {
                    match kind {
                        ContractKind::LoopInvariant => {
                            saw_inv = true;
                            assert_eq!(*loop_header, None);
                        }
                        ContractKind::LoopDecreases => {
                            saw_dec = true;
                            assert!(loop_header.is_some());
                        }
                        _ => {}
                    }
                }
            }
        }
        assert!(saw_inv && saw_dec);
    }
}

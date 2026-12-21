//! Capability analysis, static devirtualization, and stack-frame planning for C11 codegen.

use crate::codegen::{coerce_err_expr_with_helpers, HelperEmitter};
use crate::mangle::{mangle_field_name, mangle_fn_name, mangle_ident};
use crate::rc::{infer_program_type_info, is_result_ty, ErrCollector, ProgramTypeInfo};
use crate::types::CTypeRegistry;
use faro_mir::{
    BlockId, ContractMode, MirCallee, MirConst, MirFn, MirFnId, MirProgram, MirStmt, Operand,
    Place, Projection, Rvalue, Terminator,
};
use faro_syntax::ast::ParamMode;
use faro_types::ty::{PrimTy, Ty};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;

/// Dispatch strategy for a capability across the whole program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CapDispatchMode {
    Devirtualized {
        impl_type: String,
        ops: BTreeMap<String, MirFnId>,
    },
    Dynamic,
}

/// Whole-program capability analysis result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapAnalysis {
    pub caps: BTreeMap<String, CapDispatchMode>,
    pub cap_using_fns: BTreeSet<MirFnId>,
    pub op_order: BTreeMap<String, Vec<String>>,
}

/// Metadata for a single `MirStmt::PushCap` site within a function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PushCapSite {
    pub(crate) index: usize,
    pub(crate) bb: BlockId,
    pub(crate) stmt_idx: usize,
    pub(crate) cap_name: String,
    pub(crate) is_inout: bool,
    pub(crate) val_ty: Ty,
    pub(crate) impl_type: Option<String>,
}

/// Per-function CFG analysis of `PushCap` / `PopCap` pairing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FnCapStackPlan {
    pub(crate) pushes: Vec<PushCapSite>,
    pub(crate) push_index_by_site: BTreeMap<(BlockId, usize), usize>,
    pub(crate) pop_targets: BTreeMap<(BlockId, usize), Vec<usize>>,
    pub(crate) pushed_caps: BTreeSet<String>,
    pub(crate) needs_runtime_stack: bool,
}

/// Canonical C signature metadata for a single operation in a `Dynamic` capability vtable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DynamicVtableOp {
    pub(crate) op_name: String,
    pub(crate) field_name: String,
    pub(crate) ret_ty: Ty,
    pub(crate) is_fallible: bool,
    pub(crate) params: Vec<(ParamMode, Ty)>,
    pub(crate) needs_caps: bool,
}

/// Analyzes `program.cap_impls`, `PushCap` bindings, and call graph to classify each
/// capability as [`CapDispatchMode::Devirtualized`] or [`CapDispatchMode::Dynamic`]
/// and compute the transitive closure of [`CapAnalysis::cap_using_fns`].
pub fn analyze_caps(program: &MirProgram) -> CapAnalysis {
    analyze_caps_with_mode(program, ContractMode::All)
}

/// Contract-mode-aware variant of [`analyze_caps`] so inactive contract `eval_fn`s
/// do not unnecessarily pull functions into `cap_using_fns`.
pub(crate) fn analyze_caps_with_mode(
    program: &MirProgram,
    contract_mode: ContractMode,
) -> CapAnalysis {
    let mut grouped: BTreeMap<String, BTreeMap<String, BTreeMap<String, MirFnId>>> =
        BTreeMap::new();
    let mut op_sets: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    for ((cap_name, impl_type), ops) in &program.cap_impls {
        grouped
            .entry(cap_name.clone())
            .or_default()
            .insert(impl_type.clone(), ops.clone());
        let set = op_sets.entry(cap_name.clone()).or_default();
        for op_name in ops.keys() {
            set.insert(op_name.clone());
        }
    }

    let type_info = infer_program_type_info(program);
    let mut push_bound_impls: BTreeMap<String, Vec<Option<String>>> = BTreeMap::new();
    for func in &program.fns {
        for bb in &func.blocks {
            for stmt in &bb.stmts {
                if let MirStmt::PushCap {
                    cap_name,
                    value,
                    inout_place,
                    ..
                } = stmt
                {
                    let ty =
                        resolve_push_cap_ty(program, func, &type_info, value, inout_place.as_ref());
                    let impl_name = ty
                        .as_ref()
                        .and_then(|t| resolve_impl_name_for_ty(t, grouped.get(cap_name)));
                    push_bound_impls
                        .entry(cap_name.clone())
                        .or_default()
                        .push(impl_name);
                }
            }
        }
    }

    let mut caps = BTreeMap::new();
    let mut op_order = BTreeMap::new();
    for (cap_name, impls) in &grouped {
        let ops_vec: Vec<String> = op_sets
            .get(cap_name)
            .map(|s| s.iter().cloned().collect())
            .unwrap_or_default();
        op_order.insert(cap_name.clone(), ops_vec);

        let mode = if impls.len() == 1 {
            let (only_impl, ops) = impls.iter().next().expect("checked len == 1");
            let pushes_match = push_bound_impls.get(cap_name).is_none_or(|bound| {
                bound
                    .iter()
                    .all(|b| b.as_deref() == Some(only_impl.as_str()))
            });
            if pushes_match {
                CapDispatchMode::Devirtualized {
                    impl_type: only_impl.clone(),
                    ops: ops.clone(),
                }
            } else {
                CapDispatchMode::Dynamic
            }
        } else {
            CapDispatchMode::Dynamic
        };
        caps.insert(cap_name.clone(), mode);
    }

    let cap_using_fns = compute_cap_using_fns(program, contract_mode);

    CapAnalysis {
        caps,
        cap_using_fns,
        op_order,
    }
}

fn compute_cap_using_fns(program: &MirProgram, contract_mode: ContractMode) -> BTreeSet<MirFnId> {
    let mut using = BTreeSet::new();

    for func in &program.fns {
        let mut direct = false;
        for bb in &func.blocks {
            for stmt in &bb.stmts {
                if matches!(stmt, MirStmt::PushCap { .. } | MirStmt::PopCap) {
                    direct = true;
                    break;
                }
            }
            if matches!(
                &bb.terminator,
                Terminator::Call {
                    callee: MirCallee::CapOp { cap_name, .. },
                    ..
                } if cap_name != "Hardware"
            ) {
                direct = true;
            }
            if direct {
                break;
            }
        }
        if direct {
            using.insert(func.id);
        }
    }

    loop {
        let prev_len = using.len();

        // Any closure or FnRef in `using` can potentially be called via Indirect / closure-taking Builtin.
        let mut any_cap_fn_value = false;
        for func in &program.fns {
            if fn_takes_cap_fn_value(func, &using) {
                any_cap_fn_value = true;
                break;
            }
        }

        for func in &program.fns {
            if using.contains(&func.id) {
                continue;
            }
            let mut needs = false;

            if contract_clauses_active_requires(func, contract_mode)
                && func.requires.iter().any(|c| using.contains(&c.eval_fn))
            {
                needs = true;
            }
            if contract_mode == ContractMode::All
                && (func.old_captures.iter().any(|c| using.contains(&c.eval_fn))
                    || func.ensures.iter().any(|c| using.contains(&c.eval_fn))
                    || func.onfails.iter().any(|c| using.contains(&c.eval_fn)))
            {
                needs = true;
            }

            if !needs {
                for bb in &func.blocks {
                    for stmt in &bb.stmts {
                        match stmt {
                            MirStmt::InvariantCheck {
                                type_name, is_ctor, ..
                            } => {
                                if invariant_active(program, type_name, *is_ctor, contract_mode) {
                                    if let Some(sdef) = program.structs.get(type_name) {
                                        if sdef
                                            .invariants
                                            .iter()
                                            .any(|inv| using.contains(&inv.eval_fn))
                                        {
                                            needs = true;
                                            break;
                                        }
                                    }
                                }
                            }
                            MirStmt::DiscardUnique { local, .. } => {
                                if let Some(l) = func.locals.get(local.0) {
                                    let mut seen = BTreeSet::new();
                                    if ty_discard_uses_cap(program, &l.ty, &using, &mut seen) {
                                        needs = true;
                                        break;
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    if needs {
                        break;
                    }
                    if let Terminator::Call { callee, .. } = &bb.terminator {
                        match callee {
                            MirCallee::Fn(target) => {
                                if using.contains(target) {
                                    needs = true;
                                }
                            }
                            MirCallee::Indirect(_) => {
                                if any_cap_fn_value {
                                    needs = true;
                                }
                            }
                            MirCallee::Builtin { target, method } => {
                                if any_cap_fn_value
                                    && matches!(
                                        (target.as_str(), method.as_str()),
                                        ("Shared", "update") | ("Range", "forall" | "exists")
                                    )
                                {
                                    needs = true;
                                }
                            }
                            MirCallee::CapOp { cap_name, .. } if cap_name != "Hardware" => {
                                needs = true;
                            }
                            MirCallee::CapOp { .. } => {}
                        }
                    }
                    if needs {
                        break;
                    }
                }
            }

            if needs {
                using.insert(func.id);
            }
        }

        if using.len() == prev_len {
            break;
        }
    }

    using
}

fn contract_clauses_active_requires(func: &MirFn, mode: ContractMode) -> bool {
    match mode {
        ContractMode::All => true,
        ContractMode::PubOnly => func.is_pub,
        ContractMode::None => false,
    }
}

fn invariant_active(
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

fn ty_discard_uses_cap(
    program: &MirProgram,
    ty: &Ty,
    using: &BTreeSet<MirFnId>,
    seen: &mut BTreeSet<String>,
) -> bool {
    match ty {
        Ty::Named { name, args } => {
            if let Some(sdef) = program.structs.get(name) {
                if sdef.discard_fn.is_some_and(|did| using.contains(&did)) {
                    return true;
                }
                if !seen.insert(name.clone()) {
                    return false;
                }
                return sdef
                    .fields
                    .iter()
                    .any(|(_, fty)| ty_discard_uses_cap(program, fty, using, seen));
            }
            if program.enums.contains_key(name) {
                if !seen.insert(name.clone()) {
                    return false;
                }
                if let Some(variants) = program.enum_payloads.get(name) {
                    return variants.values().any(|ptys| {
                        ptys.iter()
                            .any(|pty| ty_discard_uses_cap(program, pty, using, seen))
                    });
                }
            }
            args.iter()
                .any(|a| ty_discard_uses_cap(program, a, using, seen))
        }
        Ty::Tuple(elems) => elems
            .iter()
            .any(|e| ty_discard_uses_cap(program, e, using, seen)),
        Ty::Array(elem, _) => ty_discard_uses_cap(program, elem, using, seen),
        _ => false,
    }
}

fn fn_takes_cap_fn_value(func: &MirFn, using: &BTreeSet<MirFnId>) -> bool {
    let op_is_cap_fn = |op: &Operand| -> bool {
        matches!(op, Operand::Const(MirConst::FnRef(id)) if using.contains(id))
    };
    for bb in &func.blocks {
        for stmt in &bb.stmts {
            match stmt {
                MirStmt::Assign(_, rv) => match rv {
                    Rvalue::Closure { fn_id, captures } => {
                        if using.contains(fn_id) || captures.iter().any(|(_, op)| op_is_cap_fn(op))
                        {
                            return true;
                        }
                    }
                    Rvalue::Use(op)
                    | Rvalue::Unary(_, op)
                    | Rvalue::Len(op)
                    | Rvalue::Discriminant(op)
                    | Rvalue::ExtractField { base: op, .. }
                    | Rvalue::MatchTest { scrutinee: op, .. }
                    | Rvalue::WrapResult { value: op, .. } => {
                        if op_is_cap_fn(op) {
                            return true;
                        }
                    }
                    Rvalue::WrapOption(Some(op)) => {
                        if op_is_cap_fn(op) {
                            return true;
                        }
                    }
                    Rvalue::Binary(_, a, b) | Rvalue::ArrayRepeat { elem: a, count: b } => {
                        if op_is_cap_fn(a) || op_is_cap_fn(b) {
                            return true;
                        }
                    }
                    Rvalue::Tuple(ops) | Rvalue::Array(ops) | Rvalue::Enum { fields: ops, .. } => {
                        if ops.iter().any(op_is_cap_fn) {
                            return true;
                        }
                    }
                    Rvalue::Struct { fields, .. }
                        if fields.iter().any(|(_, op)| op_is_cap_fn(op)) =>
                    {
                        return true;
                    }
                    _ => {}
                },
                MirStmt::WriteStatic { value, .. }
                | MirStmt::PushCap { value, .. }
                | MirStmt::InvariantCheck { value, .. } => {
                    if op_is_cap_fn(value) {
                        return true;
                    }
                }
                MirStmt::ContractCheck { cond, .. } => {
                    if op_is_cap_fn(cond) {
                        return true;
                    }
                }
                MirStmt::DiscardUnique { .. } | MirStmt::PopCap | MirStmt::Nop => {}
            }
        }
        match &bb.terminator {
            Terminator::Return(op) | Terminator::Fail(op) | Terminator::Branch { cond: op, .. } => {
                if op_is_cap_fn(op) {
                    return true;
                }
            }
            Terminator::Call { callee, args, .. } => {
                if let MirCallee::Indirect(op) = callee {
                    if op_is_cap_fn(op) {
                        return true;
                    }
                }
                if args.iter().any(|a| op_is_cap_fn(&a.operand)) {
                    return true;
                }
            }
            Terminator::Goto(_) | Terminator::Trap { .. } | Terminator::Unreachable => {}
        }
    }
    false
}

fn resolve_place_ty_basic(program: &MirProgram, func: &MirFn, place: &Place) -> Option<Ty> {
    let mut ty = func.locals.get(place.local.0).map(|l| l.ty.clone())?;
    for proj in &place.projections {
        ty = match proj {
            Projection::Field(fname) => match &ty {
                Ty::Named { name, args } if name == "Mmio" => {
                    let Some(Ty::Named { name: sname, .. }) = args.first() else {
                        return None;
                    };
                    let sdef = program.structs.get(sname)?;
                    sdef.fields
                        .iter()
                        .find(|(f, _)| f == fname)
                        .map(|(_, fty)| fty.clone())?
                }
                Ty::Named { name, .. } if name == "PanicInfo" && fname == "message" => {
                    Ty::Prim(PrimTy::Str)
                }
                Ty::Named { name, .. } if name == "ProcessOutput" => match fname.as_str() {
                    "code" => Ty::Prim(PrimTy::I32),
                    "stdout" | "stderr" => Ty::Prim(PrimTy::String),
                    _ => return None,
                },
                Ty::Named { name, .. } => {
                    let sdef = program.structs.get(name)?;
                    sdef.fields
                        .iter()
                        .find(|(f, _)| f == fname)
                        .map(|(_, fty)| fty.clone())?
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

pub(crate) fn resolve_push_cap_ty(
    program: &MirProgram,
    func: &MirFn,
    type_info: &ProgramTypeInfo,
    value: &Operand,
    inout_place: Option<&Place>,
) -> Option<Ty> {
    if let Some(p) = inout_place {
        if let Some(l) = func.locals.get(p.local.0) {
            if p.projections.is_empty() {
                return Some(type_info.effective_local_ty(func, l.id).clone());
            }
        }
        return resolve_place_ty_basic(program, func, p);
    }
    match value {
        Operand::Copy(p) | Operand::Move(p) => {
            if p.projections.is_empty() {
                return func
                    .locals
                    .get(p.local.0)
                    .map(|l| type_info.effective_local_ty(func, l.id).clone());
            }
            resolve_place_ty_basic(program, func, p)
        }
        Operand::Const(c) => match c {
            MirConst::Unit => Some(Ty::Prim(PrimTy::Unit)),
            MirConst::Bool(_) => Some(Ty::Prim(PrimTy::Bool)),
            MirConst::Char(_) => Some(Ty::Prim(PrimTy::Char)),
            MirConst::Int(_, ty) | MirConst::Float(_, ty) => Some(ty.clone()),
            MirConst::Str(_) => Some(Ty::Prim(PrimTy::String)),
            MirConst::FnRef(fid) => program.get_fn(*fid).map(|f| Ty::Fn {
                params: f.params.iter().map(|p| (p.mode, p.ty.clone())).collect(),
                ret: Box::new(faro_types::ty::RetTy {
                    ty: f.ret_ty.clone(),
                    errors: BTreeSet::new(),
                }),
                uses: Vec::new(),
            }),
        },
    }
}

pub(crate) fn resolve_impl_name_for_ty(
    ty: &Ty,
    cap_impls_for_cap: Option<&BTreeMap<String, BTreeMap<String, MirFnId>>>,
) -> Option<String> {
    match ty {
        Ty::Named { name, .. } => {
            if name == "String" {
                if let Some(impls) = cap_impls_for_cap {
                    if !impls.contains_key("String") && impls.contains_key("str") {
                        return Some("str".to_string());
                    }
                }
            }
            Some(name.clone())
        }
        Ty::Prim(PrimTy::String | PrimTy::Str | PrimTy::StaticStr) | Ty::StrLit => {
            if let Some(impls) = cap_impls_for_cap {
                if impls.contains_key("String") {
                    return Some("String".to_string());
                }
                if impls.contains_key("str") {
                    return Some("str".to_string());
                }
            }
            Some("String".to_string())
        }
        Ty::Prim(p) => Some(p.name().to_string()),
        _ => None,
    }
}

/// Resolves the MIR type for an implementation type name of a capability.
pub(crate) fn resolve_cap_impl_ty(
    program: &MirProgram,
    impl_type: &str,
    ops: &BTreeMap<String, MirFnId>,
) -> Ty {
    for &fn_id in ops.values() {
        if let Some(f) = program.get_fn(fn_id) {
            if let Some(p0) = f.params.first() {
                if p0.name == "self" {
                    return p0.ty.clone();
                }
            }
        }
    }
    if let Some(prim) = PrimTy::from_name(impl_type) {
        return Ty::Prim(prim);
    }
    Ty::Named {
        name: impl_type.to_string(),
        args: Vec::new(),
    }
}

/// Analyzes `PushCap`/`PopCap` stack pairing across the CFG of `func`.
pub(crate) fn analyze_fn_cap_stacks(
    program: &MirProgram,
    func: &MirFn,
    type_info: &ProgramTypeInfo,
) -> FnCapStackPlan {
    let mut pushes = Vec::new();
    let mut push_index_by_site = BTreeMap::new();
    let mut pushed_caps = BTreeSet::new();

    for bb in &func.blocks {
        for (stmt_idx, stmt) in bb.stmts.iter().enumerate() {
            if let MirStmt::PushCap {
                cap_name,
                value,
                inout_place,
                ..
            } = stmt
            {
                let idx = pushes.len();
                let val_ty =
                    resolve_push_cap_ty(program, func, type_info, value, inout_place.as_ref())
                        .unwrap_or(Ty::Prim(PrimTy::Unit));
                let impl_type = resolve_impl_name_for_ty(&val_ty, None);
                pushes.push(PushCapSite {
                    index: idx,
                    bb: bb.id,
                    stmt_idx,
                    cap_name: cap_name.clone(),
                    is_inout: inout_place.is_some(),
                    val_ty,
                    impl_type,
                });
                push_index_by_site.insert((bb.id, stmt_idx), idx);
                pushed_caps.insert(cap_name.clone());
            }
        }
    }

    let mut pop_targets: BTreeMap<(BlockId, usize), BTreeSet<usize>> = BTreeMap::new();
    if !func.blocks.is_empty() && !pushes.is_empty() {
        let mut visited: BTreeSet<(usize, Vec<usize>)> = BTreeSet::new();
        let mut queue: VecDeque<(usize, Vec<usize>)> = VecDeque::new();
        visited.insert((0, Vec::new()));
        queue.push_back((0, Vec::new()));

        while let Some((bb_idx, mut stack)) = queue.pop_front() {
            let Some(bb) = func.blocks.get(bb_idx) else {
                continue;
            };
            for (stmt_idx, stmt) in bb.stmts.iter().enumerate() {
                match stmt {
                    MirStmt::PushCap { .. } => {
                        if let Some(&k) = push_index_by_site.get(&(bb.id, stmt_idx)) {
                            if !stack.contains(&k) {
                                stack.push(k);
                            }
                        }
                    }
                    MirStmt::PopCap => {
                        if let Some(k) = stack.pop() {
                            pop_targets.entry((bb.id, stmt_idx)).or_default().insert(k);
                        }
                    }
                    _ => {}
                }
            }
            let succs: Vec<BlockId> = match &bb.terminator {
                Terminator::Goto(t) => vec![*t],
                Terminator::Branch {
                    then_bb, else_bb, ..
                } => vec![*then_bb, *else_bb],
                Terminator::Call {
                    next_bb,
                    unwind_fail_bb,
                    ..
                } => {
                    let mut v = vec![*next_bb];
                    if let Some(u) = unwind_fail_bb {
                        v.push(*u);
                    }
                    v
                }
                Terminator::Return(_)
                | Terminator::Fail(_)
                | Terminator::Trap { .. }
                | Terminator::Unreachable => Vec::new(),
            };
            for succ in succs {
                if succ.0 < func.blocks.len() && visited.insert((succ.0, stack.clone())) {
                    queue.push_back((succ.0, stack.clone()));
                }
            }
        }
    }

    let pop_targets_vec: BTreeMap<(BlockId, usize), Vec<usize>> = pop_targets
        .into_iter()
        .map(|(k, v)| (k, v.into_iter().collect()))
        .collect();
    let needs_runtime_stack = pop_targets_vec.values().any(|v| v.len() > 1);

    FnCapStackPlan {
        pushes,
        push_index_by_site,
        pop_targets: pop_targets_vec,
        pushed_caps,
        needs_runtime_stack,
    }
}

/// Computes canonical vtable op signatures for every `Dynamic` capability.
pub(crate) fn compute_dynamic_vtable_ops(
    program: &MirProgram,
    cap_analysis: &CapAnalysis,
    type_info: &ProgramTypeInfo,
) -> BTreeMap<String, Vec<DynamicVtableOp>> {
    let mut out = BTreeMap::new();
    for (cap_name, mode) in &cap_analysis.caps {
        if *mode != CapDispatchMode::Dynamic {
            continue;
        }
        let op_names = cap_analysis
            .op_order
            .get(cap_name)
            .cloned()
            .unwrap_or_default();
        let mut ops = Vec::with_capacity(op_names.len());
        for op_name in op_names {
            let mut impl_fns = Vec::new();
            for ((c, _), cap_ops) in &program.cap_impls {
                if c == cap_name {
                    if let Some(&fid) = cap_ops.get(&op_name) {
                        if let Some(f) = program.get_fn(fid) {
                            impl_fns.push(f);
                        }
                    }
                }
            }
            let Some(first_fn) = impl_fns.first().copied() else {
                continue;
            };
            let has_self = first_fn.params.first().is_some_and(|p| p.name == "self");
            let offset = usize::from(has_self);
            let params: Vec<(ParamMode, Ty)> = first_fn.params[offset..]
                .iter()
                .map(|p| (p.mode, p.ty.clone()))
                .collect();
            let needs_caps = impl_fns
                .iter()
                .any(|f| cap_analysis.cap_using_fns.contains(&f.id));
            let is_fallible = impl_fns
                .iter()
                .any(|f| f.is_fallible || is_result_ty(&f.ret_ty));
            let ret_ty = if is_fallible {
                let ok_ty = match &first_fn.ret_ty {
                    Ty::Named { name, args } if name == "Result" && !args.is_empty() => {
                        args[0].clone()
                    }
                    other => other.clone(),
                };
                let mut errs = ErrCollector::default();
                for f in &impl_fns {
                    let f_ret = type_info.fn_c_ret_ty(f);
                    if let Ty::Named { name, args } = &f_ret {
                        if name == "Result" && args.len() >= 2 {
                            errs.add_ty(program, &args[1]);
                        }
                    }
                    if let Some(err_ty) = type_info.fn_err_tys.get(&f.id) {
                        errs.add_ty(program, err_ty);
                    }
                }
                let merged_err = errs.to_ty();
                Ty::Named {
                    name: "Result".into(),
                    args: vec![ok_ty, merged_err],
                }
            } else {
                type_info.fn_c_ret_ty(first_fn)
            };
            ops.push(DynamicVtableOp {
                op_name: op_name.clone(),
                field_name: mangle_field_name(&op_name),
                ret_ty,
                is_fallible,
                params,
                needs_caps,
            });
        }
        out.insert(cap_name.clone(), ops);
    }
    out
}

/// Emits `FaroCapCtx` forward typedef, per-cap vtable/frame typedefs, and `struct FaroCapCtx`.
pub(crate) fn emit_cap_type_decls(
    program: &MirProgram,
    cap_analysis: &CapAnalysis,
    dynamic_ops: &BTreeMap<String, Vec<DynamicVtableOp>>,
    types: &CTypeRegistry,
    out: &mut String,
) -> Result<(), String> {
    if cap_analysis.caps.is_empty() {
        return Ok(());
    }
    out.push_str("/* Capability contexts, stack frames, and dynamic vtables */\n");
    out.push_str("typedef struct FaroCapCtx FaroCapCtx;\n\n");

    for (cap_name, mode) in &cap_analysis.caps {
        let cap_c = mangle_ident(cap_name);
        match mode {
            CapDispatchMode::Devirtualized { impl_type, ops } => {
                let impl_ty = resolve_cap_impl_ty(program, impl_type, ops);
                let impl_c = types.c_type_of(&impl_ty).ok_or_else(|| {
                    format!("unregistered capability impl type `{}`", impl_ty.display())
                })?;
                let _ = writeln!(out, "typedef struct FaroCapFrame_{cap_c} {{");
                let _ = writeln!(out, "    {impl_c} *self;");
                let _ = writeln!(out, "    struct FaroCapFrame_{cap_c} *prev;");
                let _ = writeln!(out, "}} FaroCapFrame_{cap_c};\n");
            }
            CapDispatchMode::Dynamic => {
                let vtable_ops = dynamic_ops.get(cap_name).map(Vec::as_slice).unwrap_or(&[]);
                let _ = writeln!(out, "typedef struct FaroCapVtable_{cap_c} {{");
                if vtable_ops.is_empty() {
                    out.push_str("    uint8_t _unused;\n");
                } else {
                    for op in vtable_ops {
                        let ret_c = types.c_type_of(&op.ret_ty).ok_or_else(|| {
                            format!(
                                "unregistered capability return type `{}`",
                                op.ret_ty.display()
                            )
                        })?;
                        let mut sig_params = vec!["void *self".to_string()];
                        for (pmode, pty) in &op.params {
                            let p_c = types.c_type_of(pty).ok_or_else(|| {
                                format!("unregistered capability param type `{}`", pty.display())
                            })?;
                            if *pmode == ParamMode::Inout {
                                sig_params.push(format!("{p_c} *"));
                            } else {
                                sig_params.push(p_c);
                            }
                        }
                        if op.needs_caps {
                            sig_params.push("FaroCapCtx *faro_caps".to_string());
                        }
                        let _ = writeln!(
                            out,
                            "    {ret_c} (*{})({});",
                            op.field_name,
                            sig_params.join(", ")
                        );
                    }
                }
                let _ = writeln!(out, "}} FaroCapVtable_{cap_c};\n");

                let _ = writeln!(out, "typedef struct FaroCapFrame_{cap_c} {{");
                let _ = writeln!(out, "    void *self;");
                let _ = writeln!(out, "    const FaroCapVtable_{cap_c} *vtable;");
                let _ = writeln!(out, "    struct FaroCapFrame_{cap_c} *prev;");
                let _ = writeln!(out, "}} FaroCapFrame_{cap_c};\n");
            }
        }
    }

    out.push_str("struct FaroCapCtx {\n");
    for cap_name in cap_analysis.caps.keys() {
        let cap_c = mangle_ident(cap_name);
        let _ = writeln!(out, "    FaroCapFrame_{cap_c} *cap_{cap_c};");
    }
    out.push_str("};\n\n");
    Ok(())
}

/// Emits adapter functions and `static const FaroCapVtable_*` instances for `Dynamic` capabilities.
#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_cap_vtables_and_adapters(
    program: &MirProgram,
    cap_analysis: &CapAnalysis,
    dynamic_ops: &BTreeMap<String, Vec<DynamicVtableOp>>,
    type_info: &ProgramTypeInfo,
    types: &CTypeRegistry,
    fn_names: &BTreeMap<MirFnId, String>,
    helpers: &mut HelperEmitter<'_>,
    out: &mut String,
) -> Result<(), String> {
    if cap_analysis.caps.is_empty() {
        return Ok(());
    }
    let mut has_dynamic = false;
    for (cap_name, mode) in &cap_analysis.caps {
        if *mode != CapDispatchMode::Dynamic {
            continue;
        }
        if !has_dynamic {
            out.push_str("/* Dynamic capability adapters and vtables */\n");
            has_dynamic = true;
        }
        let cap_c = mangle_ident(cap_name);
        let vtable_ops = dynamic_ops.get(cap_name).map(Vec::as_slice).unwrap_or(&[]);

        for ((c_name, impl_type), impl_ops) in &program.cap_impls {
            if c_name != cap_name {
                continue;
            }
            let impl_c_name = mangle_ident(impl_type);
            let mut vtable_inits = Vec::with_capacity(vtable_ops.len());

            for vop in vtable_ops {
                let Some(&op_fn_id) = impl_ops.get(&vop.op_name) else {
                    continue;
                };
                let op_fn = program
                    .get_fn(op_fn_id)
                    .ok_or_else(|| format!("missing cap impl fn {op_fn_id}"))?;
                let c_fn = fn_names
                    .get(&op_fn_id)
                    .ok_or_else(|| format!("missing mangled name for {op_fn_id}"))?;
                let op_c_name = mangle_ident(&vop.op_name);
                let adapt_name = format!("faro_cap_adapt_{cap_c}_{impl_c_name}_{op_c_name}");

                let ret_c = types.c_type_of(&vop.ret_ty).ok_or_else(|| {
                    format!(
                        "unregistered capability return type `{}`",
                        vop.ret_ty.display()
                    )
                })?;
                let mut adapt_params = vec!["void *raw_self".to_string()];
                let mut fwd_args = Vec::new();

                let has_self = op_fn.params.first().is_some_and(|p| p.name == "self");
                if has_self {
                    let self_param = &op_fn.params[0];
                    let self_c = types.c_type_of(&self_param.ty).ok_or_else(|| {
                        format!(
                            "unregistered capability self type `{}`",
                            self_param.ty.display()
                        )
                    })?;
                    let self_expr = match self_param.mode {
                        ParamMode::Inout => format!("({self_c} *)raw_self"),
                        ParamMode::Borrow => format!("(*(const {self_c} *)raw_self)"),
                        ParamMode::Take => {
                            if let Some(dup_fn) = types.dup_fn_name(&self_param.ty) {
                                format!("{dup_fn}(*(const {self_c} *)raw_self)")
                            } else {
                                format!("(*(const {self_c} *)raw_self)")
                            }
                        }
                    };
                    fwd_args.push(self_expr);
                }

                for (i, (pmode, pty)) in vop.params.iter().enumerate() {
                    let p_c = types.c_type_of(pty).ok_or_else(|| {
                        format!("unregistered capability param type `{}`", pty.display())
                    })?;
                    let arg_name = format!("arg_{i}");
                    if *pmode == ParamMode::Inout {
                        adapt_params.push(format!("{p_c} *{arg_name}"));
                    } else {
                        adapt_params.push(format!("{p_c} {arg_name}"));
                    }
                    fwd_args.push(arg_name);
                }
                if vop.needs_caps {
                    adapt_params.push("FaroCapCtx *faro_caps".to_string());
                    if cap_analysis.cap_using_fns.contains(&op_fn_id) {
                        fwd_args.push("faro_caps".to_string());
                    }
                }

                let _ = writeln!(
                    out,
                    "FARO_MAYBE_UNUSED static {ret_c} {adapt_name}({}) {{",
                    adapt_params.join(", ")
                );
                if !has_self {
                    out.push_str("    (void)raw_self;\n");
                }
                if vop.needs_caps && !cap_analysis.cap_using_fns.contains(&op_fn_id) {
                    out.push_str("    (void)faro_caps;\n");
                }
                let actual_ret_ty = type_info.fn_c_ret_ty(op_fn);
                let actual_c = types
                    .c_type_of(&actual_ret_ty)
                    .ok_or_else(|| format!("unregistered type `{}`", actual_ret_ty.display()))?;
                if vop.is_fallible && !op_fn.is_fallible && is_result_ty(&vop.ret_ty) {
                    let _ = writeln!(out, "    {actual_c} raw = {c_fn}({});", fwd_args.join(", "));
                    let _ = writeln!(out, "    {ret_c} out = {{0}};");
                    out.push_str("    out.is_ok = true;\n");
                    out.push_str("    out.u.ok = raw;\n");
                    out.push_str("    return out;\n");
                } else if vop.is_fallible
                    && is_result_ty(&vop.ret_ty)
                    && is_result_ty(&actual_ret_ty)
                    && actual_c != ret_c
                {
                    let actual_err_ty = match &actual_ret_ty {
                        Ty::Named { name, args } if name == "Result" && args.len() >= 2 => {
                            args[1].clone()
                        }
                        _ => Ty::Prim(PrimTy::Unit),
                    };
                    let vop_err_ty = match &vop.ret_ty {
                        Ty::Named { name, args } if name == "Result" && args.len() >= 2 => {
                            args[1].clone()
                        }
                        _ => Ty::Prim(PrimTy::Unit),
                    };
                    let coerced_err = coerce_err_expr_with_helpers(
                        program,
                        types,
                        helpers,
                        &op_fn.name,
                        "raw.u.err",
                        &actual_err_ty,
                        &vop_err_ty,
                    )?;
                    let _ = writeln!(out, "    {actual_c} raw = {c_fn}({});", fwd_args.join(", "));
                    let _ = writeln!(out, "    {ret_c} out = {{0}};");
                    out.push_str("    if (raw.is_ok) {\n");
                    out.push_str("        out.is_ok = true;\n");
                    out.push_str("        out.u.ok = raw.u.ok;\n");
                    out.push_str("    } else {\n");
                    out.push_str("        out.is_ok = false;\n");
                    let _ = writeln!(out, "        out.u.err = {coerced_err};");
                    out.push_str("    }\n");
                    out.push_str("    return out;\n");
                } else {
                    let _ = writeln!(out, "    return {c_fn}({});", fwd_args.join(", "));
                }
                out.push_str("}\n\n");
                vtable_inits.push(format!("    .{} = {adapt_name}", vop.field_name));
            }

            let vt_name = format!("faro_cap_vt_{cap_c}_{impl_c_name}");
            let _ = writeln!(
                out,
                "FARO_MAYBE_UNUSED static const FaroCapVtable_{cap_c} {vt_name} = {{"
            );
            if vtable_inits.is_empty() {
                out.push_str("    ._unused = 0u\n");
            } else {
                out.push_str(&vtable_inits.join(",\n"));
                out.push('\n');
            }
            out.push_str("};\n\n");
        }
    }
    Ok(())
}

/// Returns the deterministic C vtable variable name for a `(cap_name, impl_type)` pair.
pub(crate) fn cap_vtable_c_name(cap_name: &str, impl_type: &str) -> String {
    format!(
        "faro_cap_vt_{}_{}",
        mangle_ident(cap_name),
        mangle_ident(impl_type)
    )
}

/// Ensures `mangle_fn_name` stays used/referenced cleanly if needed by tests.
#[allow(dead_code)]
pub(crate) fn debug_cap_fn_name(program: &MirProgram, fn_id: MirFnId) -> String {
    mangle_fn_name(program, fn_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use faro_check::{check_workspace_detailed, SourceFile};
    use faro_mir::lower_workspace;

    fn lower_test_src(src: &str) -> MirProgram {
        let checked = check_workspace_detailed(&[SourceFile {
            name: "caps_unit.faro".to_string(),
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
    fn devirtualizes_single_impl_and_propagates_cap_using_fns() {
        let src = r#"
pub cap Clock {
    fn now(self) -> u64
}
struct FakeClock {
    t: u64,
}
impl Clock for FakeClock {
    fn now(self) -> u64 {
        return self.t
    }
}
fn pure_add(a: u64, b: u64) -> u64 {
    return a + b
}
fn read_plus_one() -> u64 {
    return pure_add(Clock.now(), 1)
}
pub fn run_test() -> u64 {
    let clk = FakeClock(t: 41)
    with { Clock: clk } {
        return read_plus_one()
    }
}
"#;
        let prog = lower_test_src(src);
        let analysis = analyze_caps(&prog);
        assert_eq!(analysis.caps.len(), 1);
        match analysis.caps.get("Clock") {
            Some(CapDispatchMode::Devirtualized { impl_type, ops }) => {
                assert_eq!(impl_type, "FakeClock");
                assert!(ops.contains_key("now"));
            }
            other => panic!("expected Devirtualized Clock, got {other:?}"),
        }

        let pure_id = prog.lookup_fn("caps_unit.faro", "pure_add").unwrap();
        let read_id = prog.lookup_fn("caps_unit.faro", "read_plus_one").unwrap();
        let run_id = prog.lookup_fn("caps_unit.faro", "run_test").unwrap();
        let impl_id = prog.lookup_cap_op("Clock", "FakeClock", "now").unwrap();

        assert!(!analysis.cap_using_fns.contains(&pure_id));
        assert!(!analysis.cap_using_fns.contains(&impl_id));
        assert!(analysis.cap_using_fns.contains(&read_id));
        assert!(analysis.cap_using_fns.contains(&run_id));
    }

    #[test]
    fn classifies_multi_impl_capability_as_dynamic() {
        let src = r#"
pub cap Counter {
    fn read(self) -> u64
}
struct Fixed {
    v: u64,
}
struct Double {
    v: u64,
}
impl Counter for Fixed {
    fn read(self) -> u64 {
        return self.v
    }
}
impl Counter for Double {
    fn read(self) -> u64 {
        return self.v * 2
    }
}
pub fn pick(flag: bool) -> u64 {
    if flag {
        with { Counter: Fixed(v: 5) } {
            return Counter.read()
        }
    } else {
        with { Counter: Double(v: 5) } {
            return Counter.read()
        }
    }
}
"#;
        let prog = lower_test_src(src);
        let analysis = analyze_caps(&prog);
        assert_eq!(
            analysis.caps.get("Counter"),
            Some(&CapDispatchMode::Dynamic)
        );
        assert_eq!(
            analysis.op_order.get("Counter"),
            Some(&vec!["read".to_string()])
        );
    }

    #[test]
    fn empty_caps_for_pure_program() {
        let src = r#"
pub fn add(a: i64, b: i64) -> i64 {
    return a + b
}
"#;
        let prog = lower_test_src(src);
        let analysis = analyze_caps(&prog);
        assert!(analysis.caps.is_empty());
        assert!(analysis.cap_using_fns.is_empty());
        assert!(analysis.op_order.is_empty());
    }
}

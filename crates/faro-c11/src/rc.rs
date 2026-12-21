//! Perceus reference-counting (RC) and FBIP reuse MIR analysis pass.

use crate::types::{CTypeRegistry, RcKind};
use faro_mir::{
    BlockId, ContractMode, LocalId, MatchTestKind, MirCallee, MirConst, MirContractClause, MirFn,
    MirFnId, MirProgram, MirStmt, Operand, Place, Projection, Rvalue, Terminator,
};
use faro_syntax::ast::{BinaryOp, ParamMode};
use faro_types::ty::{PrimTy, Ty};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Single Perceus reference-counting or FBIP reuse operation emitted in a [`BlockRcPlan`].
#[derive(Debug, Clone, PartialEq)]
pub enum RcOp {
    /// Increment / duplicate an owned reference to `LocalId` before a non-last-use read.
    Dup(LocalId),
    /// Increment / duplicate an owned reference to a projected [`Place`] read in a consuming
    /// position (where the base local is only borrowed and retains its own reference).
    DupPlace(Place),
    /// Decrement / drop an owned reference to `LocalId`.
    Drop(LocalId),
    /// Decrement / drop an owned reference at a projected [`Place`] before overwriting it.
    DropPlace(Place),
    /// Save the pre-evaluation value of `LocalId` before evaluating an overwriting RHS or
    /// call that borrows `LocalId`, then drop that saved old value after storing the new value.
    DropOld(LocalId),
    /// Save the pre-evaluation value at a projected [`Place`] before evaluating an overwriting
    /// RHS or call that reads its base local, then drop that saved old value after storing
    /// the new value.
    DropOldPlace(Place),
    /// Reuse `src`'s allocation in-place when constructing `dst` (FBIP).
    ///
    /// For `RcKind::RcHeap` types this lowers to `faro_rc_reset_reuse` (which runs the old
    /// payload's `drop_fn` before reinitializing in-place); for stack-allocated
    /// `RcKind::Composite` structs/enums it drops `src`'s old fields (`faro_drop_<T>(src)`)
    /// before overwriting `dst` in-place.
    ResetReuse { src: LocalId, dst: LocalId },
}

/// Per-basic-block Perceus RC and edge-drop schedule.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BlockRcPlan {
    pub before_stmt: BTreeMap<usize, Vec<RcOp>>,
    pub after_stmt: BTreeMap<usize, Vec<RcOp>>,
    pub before_term: Vec<RcOp>,
    pub edge_drops: BTreeMap<BlockId, Vec<LocalId>>,
    /// Callee-owned locals borrowed by a `Return`/`Fail` operand that die at the terminator
    /// and must be dropped after evaluating (and any `before_term` `DupPlace` ops on)
    /// the return/fail value.
    pub after_term_drops: Vec<LocalId>,
    /// Managed locals that are live and initialized at a fallible `Call` with
    /// `unwind_fail_bb: None` and must be dropped before auto-propagating `Fail`.
    pub auto_propagate_drops: Vec<LocalId>,
}

/// Perceus RC and FBIP reuse plan for a single [`MirFn`].
#[derive(Debug, Clone, PartialEq)]
pub struct FnRcPlan {
    pub fn_id: MirFnId,
    pub managed_locals: BTreeSet<LocalId>,
    pub blocks: BTreeMap<BlockId, BlockRcPlan>,
    pub total_rc_ops: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadKind {
    Consume,
    Borrow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ReadAccess {
    local: LocalId,
    kind: ReadKind,
}

#[derive(Debug, Default)]
struct Effects {
    def: Option<LocalId>,
    /// Projected RC place overwritten by this statement/terminator (`!place.projections.is_empty()`
    /// and resolved place type has `RcKind != RcKind::Copy`).
    def_proj: Option<Place>,
    /// `true` when `def_proj.local` is read in the RHS / call arguments / place indices.
    def_proj_reads_base: bool,
    reads: Vec<ReadAccess>,
    /// Projected RC places read in consuming positions (require `RcOp::DupPlace` before eval).
    dup_places: Vec<Place>,
    /// `true` when an `Assign` stores an RC-managed value via `Rvalue::ExtractField`
    /// (so `dst` must be duped in `after_stmt` before dropping dead aggregate bases).
    extracts_into_rc_dst: bool,
    is_ctor: bool,
}

/// Inferred effective types for fallible functions, `Result`-holding locals, and error payloads
/// that `faro-mir` leaves with `Ok`-only or `Ty::Error` placeholder `MirLocal.ty` slots.
#[derive(Debug, Clone, Default)]
pub(crate) struct ProgramTypeInfo {
    pub fn_err_tys: BTreeMap<MirFnId, Ty>,
    pub effective_local_tys: BTreeMap<(MirFnId, LocalId), Ty>,
    pub call_dual_err_tys: BTreeMap<(MirFnId, LocalId), Ty>,
}

impl ProgramTypeInfo {
    pub fn effective_local_ty<'a>(&'a self, func: &'a MirFn, local: LocalId) -> &'a Ty {
        self.effective_local_tys
            .get(&(func.id, local))
            .unwrap_or(&func.locals[local.0].ty)
    }

    pub fn fn_c_ret_ty(&self, func: &MirFn) -> Ty {
        if !func.is_fallible || is_result_ty(&func.ret_ty) {
            return func.ret_ty.clone();
        }
        let err_ty = self
            .fn_err_tys
            .get(&func.id)
            .cloned()
            .unwrap_or(Ty::Prim(PrimTy::Unit));
        Ty::Named {
            name: "Result".into(),
            args: vec![func.ret_ty.clone(), err_ty],
        }
    }
}

pub(crate) fn is_result_ty(ty: &Ty) -> bool {
    matches!(ty, Ty::Named { name, args } if name == "Result" && args.len() >= 2)
}

pub(crate) fn is_known_enum_name(program: &MirProgram, name: &str) -> bool {
    program.enums.contains_key(name) || matches!(name, "AllocErr" | "Ordering" | "IoErr")
}

pub(crate) fn builtin_cap_op_result_ty(cap_name: &str, op_name: &str) -> Option<(Ty, Ty)> {
    let io_err = Ty::Named {
        name: "IoErr".into(),
        args: Vec::new(),
    };
    match (cap_name, op_name) {
        ("Fs", "read_to_string") => Some((Ty::Prim(PrimTy::String), io_err)),
        ("Fs", "write") => Some((Ty::Prim(PrimTy::Unit), io_err)),
        ("Process", "exec") => Some((
            Ty::Named {
                name: "ProcessOutput".into(),
                args: Vec::new(),
            },
            io_err,
        )),
        _ => None,
    }
}

fn normalize_ty_for_rc(ty: &Ty) -> Ty {
    match ty {
        Ty::IntVar => Ty::Prim(PrimTy::I64),
        Ty::FloatVar => Ty::Prim(PrimTy::F64),
        Ty::StrLit => Ty::Prim(PrimTy::String),
        other => other.clone(),
    }
}

fn ret_errors_to_ty(errors: &BTreeSet<String>) -> Option<Ty> {
    if errors.is_empty() {
        None
    } else if errors.len() == 1 {
        Some(Ty::Named {
            name: errors.iter().next().unwrap().clone(),
            args: Vec::new(),
        })
    } else {
        Some(Ty::ErrorUnion(errors.clone()))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ErrCollector {
    pub(crate) enums: BTreeSet<String>,
    pub(crate) other: Option<Ty>,
}

impl ErrCollector {
    pub(crate) fn add_ty(&mut self, program: &MirProgram, ty: &Ty) -> bool {
        let mut changed = false;
        match ty {
            Ty::Error | Ty::Prim(PrimTy::Never) => {}
            Ty::ErrorUnion(es) => {
                for e in es {
                    if self.enums.insert(e.clone()) {
                        changed = true;
                    }
                }
            }
            Ty::Named { name, .. } if is_known_enum_name(program, name) => {
                if self.enums.insert(name.clone()) {
                    changed = true;
                }
            }
            other => {
                let norm = normalize_ty_for_rc(other);
                if self.other.is_none() {
                    self.other = Some(norm);
                    changed = true;
                }
            }
        }
        changed
    }

    fn add_enum_names(&mut self, names: &BTreeSet<String>) -> bool {
        let mut changed = false;
        for n in names {
            if self.enums.insert(n.clone()) {
                changed = true;
            }
        }
        changed
    }

    pub(crate) fn merge(&mut self, other: &Self) -> bool {
        let mut changed = false;
        for e in &other.enums {
            if self.enums.insert(e.clone()) {
                changed = true;
            }
        }
        if self.other.is_none() {
            if let Some(t) = &other.other {
                self.other = Some(t.clone());
                changed = true;
            }
        }
        changed
    }

    pub(crate) fn to_ty(&self) -> Ty {
        if !self.enums.is_empty() {
            if self.enums.len() == 1 {
                Ty::Named {
                    name: self.enums.iter().next().unwrap().clone(),
                    args: Vec::new(),
                }
            } else {
                Ty::ErrorUnion(self.enums.clone())
            }
        } else if let Some(t) = &self.other {
            t.clone()
        } else {
            Ty::Prim(PrimTy::Unit)
        }
    }
}

#[derive(Debug, Clone, Default)]
struct ResultLocalInfo {
    ok: Option<Ty>,
    errs: ErrCollector,
}

#[derive(Debug, Clone)]
struct CallDualInfo {
    callee_fn_id: Option<MirFnId>,
    ok: Option<Ty>,
    errs: ErrCollector,
}

fn mir_const_ty(
    program: &MirProgram,
    c: &MirConst,
    fn_err_tys: Option<&BTreeMap<MirFnId, Ty>>,
) -> Option<Ty> {
    match c {
        MirConst::Unit => Some(Ty::Prim(PrimTy::Unit)),
        MirConst::Bool(_) => Some(Ty::Prim(PrimTy::Bool)),
        MirConst::Char(_) => Some(Ty::Prim(PrimTy::Char)),
        MirConst::Int(_, ty) | MirConst::Float(_, ty) => Some(normalize_ty_for_rc(ty)),
        MirConst::Str(_) => Some(Ty::Prim(PrimTy::String)),
        MirConst::FnRef(id) => {
            let f = program.get_fn(*id)?;
            let params = f.params.iter().map(|p| (p.mode, p.ty.clone())).collect();
            let mut ret = faro_types::ty::RetTy::pure(f.ret_ty.clone());
            if f.is_fallible {
                if let Some(err_ty) = fn_err_tys.and_then(|m| m.get(id)) {
                    match err_ty {
                        Ty::Named { name, .. } if is_known_enum_name(program, name) => {
                            ret.errors.insert(name.clone());
                        }
                        Ty::ErrorUnion(es) => {
                            ret.errors.extend(es.iter().cloned());
                        }
                        _ => {}
                    }
                }
            }
            Some(Ty::Fn {
                params,
                ret: Box::new(ret),
                uses: Vec::new(),
            })
        }
    }
}

fn compute_result_side_narrowing(func: &MirFn) -> BTreeMap<BlockId, BTreeMap<LocalId, bool>> {
    let n = func.blocks.len();
    let mut in_facts: Vec<Option<BTreeMap<LocalId, bool>>> = vec![None; n];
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
        let mut last_tests: BTreeMap<LocalId, (LocalId, bool)> = BTreeMap::new();
        for stmt in &bb.stmts {
            if let MirStmt::Assign(dst, rv) = stmt {
                facts.remove(&dst.local);
                last_tests.remove(&dst.local);
                last_tests.retain(|_, (scrut, _)| *scrut != dst.local);
                if let Rvalue::MatchTest { scrutinee, test } = rv {
                    if dst.projections.is_empty() {
                        if let Operand::Copy(sp) | Operand::Move(sp) = scrutinee {
                            if sp.projections.is_empty() {
                                match test {
                                    MatchTestKind::IsOk => {
                                        last_tests.insert(dst.local, (sp.local, true));
                                    }
                                    MatchTestKind::IsErr => {
                                        last_tests.insert(dst.local, (sp.local, false));
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                }
            }
        }
        let mut edges = Vec::new();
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
                        if let Some(&(scrut, is_ok_test)) = last_tests.get(&cp.local) {
                            then_facts.insert(scrut, is_ok_test);
                            else_facts.insert(scrut, !is_ok_test);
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
                facts.remove(&dst.local);
                edges.push((*next_bb, facts.clone()));
                if let Some(u) = unwind_fail_bb {
                    edges.push((*u, facts));
                }
            }
            _ => {}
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

fn cap_op_impl_fns(program: &MirProgram, cap_name: &str, op_name: &str) -> Vec<MirFnId> {
    program
        .cap_impls
        .iter()
        .filter(|((c, _), _)| c == cap_name)
        .filter_map(|(_, ops)| ops.get(op_name).copied())
        .collect()
}

pub(crate) fn infer_program_type_info(program: &MirProgram) -> ProgramTypeInfo {
    let mut fn_err_collectors: BTreeMap<MirFnId, ErrCollector> = BTreeMap::new();
    let mut result_locals: BTreeMap<(MirFnId, LocalId), ResultLocalInfo> = BTreeMap::new();
    let mut err_payload_locals: BTreeMap<(MirFnId, LocalId), ErrCollector> = BTreeMap::new();
    let mut call_dual_locals: BTreeMap<(MirFnId, LocalId), CallDualInfo> = BTreeMap::new();
    let mut narrowing_by_fn: BTreeMap<MirFnId, BTreeMap<BlockId, BTreeMap<LocalId, bool>>> =
        BTreeMap::new();

    // Seed initial information.
    for ((cap_name, _), ops) in &program.cap_impls {
        for (op_name, &fid) in ops {
            if let Some((_, err_ty)) = builtin_cap_op_result_ty(cap_name, op_name) {
                if program.get_fn(fid).is_some_and(|f| f.is_fallible) {
                    fn_err_collectors
                        .entry(fid)
                        .or_default()
                        .add_ty(program, &err_ty);
                }
            }
        }
    }
    for func in &program.fns {
        narrowing_by_fn.insert(func.id, compute_result_side_narrowing(func));
        if func.is_fallible {
            let entry = fn_err_collectors.entry(func.id).or_default();
            if let Ty::Named { name, args } = &func.ret_ty {
                if name == "Result" && args.len() >= 2 {
                    entry.add_ty(program, &args[1]);
                }
            }
            for clause in &func.onfails {
                if let Some(eval_fn) = program.get_fn(clause.eval_fn) {
                    if let Some(err_param) = eval_fn.params.last() {
                        entry.add_ty(program, &err_param.ty);
                    }
                }
            }
        }
        for bb in &func.blocks {
            for stmt in &bb.stmts {
                match stmt {
                    MirStmt::Assign(dst, Rvalue::Closure { fn_id, .. }) => {
                        if dst.projections.is_empty() {
                            if let Some(Ty::Fn { ret, .. }) =
                                func.locals.get(dst.local.0).map(|l| &l.ty)
                            {
                                if !ret.errors.is_empty() {
                                    fn_err_collectors
                                        .entry(*fn_id)
                                        .or_default()
                                        .add_enum_names(&ret.errors);
                                }
                            }
                        }
                    }
                    MirStmt::Assign(dst, Rvalue::WrapResult { is_ok, value })
                        if dst.projections.is_empty() =>
                    {
                        let dst_ty = &func.locals[dst.local.0].ty;
                        if !is_result_ty(dst_ty) {
                            let info = result_locals.entry((func.id, dst.local)).or_default();
                            if *is_ok {
                                if *dst_ty != Ty::Error {
                                    info.ok = Some(normalize_ty_for_rc(dst_ty));
                                } else if let Some(vt) = match value {
                                    Operand::Copy(p) | Operand::Move(p) => {
                                        resolve_place_ty(program, func, p, None, None)
                                    }
                                    Operand::Const(c) => mir_const_ty(program, c, None),
                                } {
                                    if vt != Ty::Error {
                                        info.ok = Some(normalize_ty_for_rc(&vt));
                                    }
                                }
                            } else if let Operand::Const(c) = value {
                                if let Some(ct) = mir_const_ty(program, c, None) {
                                    info.errs.add_ty(program, &ct);
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            if let Terminator::Call {
                callee,
                args,
                dst,
                unwind_fail_bb: Some(_),
                ..
            } = &bb.terminator
            {
                if dst.projections.is_empty() {
                    let dst_ty = &func.locals[dst.local.0].ty;
                    if !is_result_ty(dst_ty) {
                        let mut errs = ErrCollector::default();
                        let mut callee_fn_id = None;
                        let mut ok = if *dst_ty != Ty::Error {
                            Some(normalize_ty_for_rc(dst_ty))
                        } else {
                            None
                        };
                        match callee {
                            MirCallee::Fn(cid)
                            | MirCallee::Indirect(Operand::Const(MirConst::FnRef(cid))) => {
                                callee_fn_id = Some(*cid);
                                if let Some(cf) = program.get_fn(*cid) {
                                    if let Ty::Named { name, args } = &cf.ret_ty {
                                        if name == "Result" && args.len() >= 2 {
                                            ok = Some(normalize_ty_for_rc(&args[0]));
                                            errs.add_ty(program, &args[1]);
                                        }
                                    } else {
                                        ok = Some(normalize_ty_for_rc(&cf.ret_ty));
                                    }
                                }
                            }
                            MirCallee::Indirect(op) => {
                                if let Some(Ty::Fn { ret, .. }) =
                                    operand_ty(program, func, op, None, None)
                                {
                                    ok = Some(normalize_ty_for_rc(&ret.ty));
                                    errs.add_enum_names(&ret.errors);
                                }
                            }
                            MirCallee::Builtin { target, method }
                                if (target == "Vec" && method == "try_push")
                                    || (target == "Shared" && method == "try_new") =>
                            {
                                errs.add_ty(
                                    program,
                                    &Ty::Named {
                                        name: "AllocErr".into(),
                                        args: Vec::new(),
                                    },
                                );
                            }
                            MirCallee::Builtin { target, method }
                                if target == "task" && method == "scope" =>
                            {
                                if let Some(body_arg) = args.first() {
                                    match &body_arg.operand {
                                        Operand::Const(MirConst::FnRef(cid)) => {
                                            callee_fn_id = Some(*cid);
                                            if let Some(cf) = program.get_fn(*cid) {
                                                if let Ty::Named { name, args } = &cf.ret_ty {
                                                    if name == "Result" && args.len() >= 2 {
                                                        ok = Some(normalize_ty_for_rc(&args[0]));
                                                        errs.add_ty(program, &args[1]);
                                                    }
                                                } else {
                                                    ok = Some(normalize_ty_for_rc(&cf.ret_ty));
                                                }
                                            }
                                        }
                                        op => {
                                            if let Some(Ty::Fn { ret, .. }) =
                                                operand_ty(program, func, op, None, None)
                                            {
                                                ok = Some(normalize_ty_for_rc(&ret.ty));
                                                errs.add_enum_names(&ret.errors);
                                            }
                                        }
                                    }
                                }
                            }
                            MirCallee::CapOp { cap_name, op_name } => {
                                let impl_fids = cap_op_impl_fns(program, cap_name, op_name);
                                if impl_fids.is_empty() {
                                    if let Some((ok_ty, err_ty)) =
                                        builtin_cap_op_result_ty(cap_name, op_name)
                                    {
                                        ok = Some(normalize_ty_for_rc(&ok_ty));
                                        errs.add_ty(program, &err_ty);
                                    }
                                } else {
                                    if impl_fids.len() == 1 {
                                        callee_fn_id = Some(impl_fids[0]);
                                    }
                                    for cid in impl_fids {
                                        if let Some(cf) = program.get_fn(cid) {
                                            if let Ty::Named { name, args } = &cf.ret_ty {
                                                if name == "Result" && args.len() >= 2 {
                                                    ok = Some(normalize_ty_for_rc(&args[0]));
                                                    errs.add_ty(program, &args[1]);
                                                }
                                            } else {
                                                ok = Some(normalize_ty_for_rc(&cf.ret_ty));
                                            }
                                        }
                                    }
                                }
                            }
                            _ => {}
                        }
                        call_dual_locals
                            .entry((func.id, dst.local))
                            .and_modify(|existing| {
                                if existing.callee_fn_id != callee_fn_id {
                                    existing.callee_fn_id = None;
                                }
                                if existing.ok.is_none() {
                                    existing.ok = ok.clone();
                                }
                                existing.errs.merge(&errs);
                            })
                            .or_insert(CallDualInfo {
                                callee_fn_id,
                                ok,
                                errs,
                            });
                    }
                }
            }
        }
    }

    // Fixed-point propagation across calls, WrapResult, Use, Eq/Ne, ExtractField, and Fail.
    loop {
        let mut changed = false;
        for func in &program.fns {
            let narrow = &narrowing_by_fn[&func.id];
            for bb in &func.blocks {
                match &bb.terminator {
                    Terminator::Call {
                        callee:
                            MirCallee::Fn(cid)
                            | MirCallee::Indirect(Operand::Const(MirConst::FnRef(cid))),
                        dst,
                        unwind_fail_bb: Some(_),
                        ..
                    } if dst.projections.is_empty() => {
                        if let Some(fn_errs) = fn_err_collectors.get(cid).cloned() {
                            if let Some(cd) = call_dual_locals.get_mut(&(func.id, dst.local)) {
                                if cd.errs.merge(&fn_errs) {
                                    changed = true;
                                }
                            }
                        }
                    }
                    Terminator::Call {
                        callee: MirCallee::CapOp { cap_name, op_name },
                        dst,
                        unwind_fail_bb: Some(_),
                        ..
                    } if dst.projections.is_empty() => {
                        for cid in cap_op_impl_fns(program, cap_name, op_name) {
                            if let Some(fn_errs) = fn_err_collectors.get(&cid).cloned() {
                                if let Some(cd) = call_dual_locals.get_mut(&(func.id, dst.local)) {
                                    if cd.errs.merge(&fn_errs) {
                                        changed = true;
                                    }
                                }
                            }
                        }
                    }
                    Terminator::Call {
                        callee,
                        args,
                        dst,
                        unwind_fail_bb: None,
                        ..
                    } if func.is_fallible
                        && !is_result_ty(&func.ret_ty)
                        && !resolve_place_ty(program, func, dst, None, None)
                            .is_some_and(|t| is_result_ty(&t)) =>
                    {
                        match callee {
                            MirCallee::Fn(cid)
                            | MirCallee::Indirect(Operand::Const(MirConst::FnRef(cid))) => {
                                if let Some(cf) = program.get_fn(*cid) {
                                    if cf.is_fallible {
                                        if let Some(fn_errs) = fn_err_collectors.get(cid).cloned() {
                                            if fn_err_collectors
                                                .entry(func.id)
                                                .or_default()
                                                .merge(&fn_errs)
                                            {
                                                changed = true;
                                            }
                                        }
                                    }
                                }
                            }
                            MirCallee::Indirect(op) => {
                                if let Some(Ty::Fn { ret, .. }) =
                                    operand_ty(program, func, op, None, None)
                                {
                                    if !ret.errors.is_empty()
                                        && fn_err_collectors
                                            .entry(func.id)
                                            .or_default()
                                            .add_enum_names(&ret.errors)
                                    {
                                        changed = true;
                                    }
                                }
                            }
                            MirCallee::Builtin { target, method }
                                if ((target == "Vec" && method == "try_push")
                                    || (target == "Shared" && method == "try_new"))
                                    && fn_err_collectors.entry(func.id).or_default().add_ty(
                                        program,
                                        &Ty::Named {
                                            name: "AllocErr".into(),
                                            args: Vec::new(),
                                        },
                                    ) =>
                            {
                                changed = true;
                            }
                            MirCallee::Builtin { target, method }
                                if target == "task" && method == "scope" =>
                            {
                                if let Some(body_arg) = args.first() {
                                    match &body_arg.operand {
                                        Operand::Const(MirConst::FnRef(cid)) => {
                                            if let Some(cf) = program.get_fn(*cid) {
                                                if cf.is_fallible {
                                                    if let Some(fn_errs) =
                                                        fn_err_collectors.get(cid).cloned()
                                                    {
                                                        if fn_err_collectors
                                                            .entry(func.id)
                                                            .or_default()
                                                            .merge(&fn_errs)
                                                        {
                                                            changed = true;
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                        op => {
                                            if let Some(Ty::Fn { ret, .. }) =
                                                operand_ty(program, func, op, None, None)
                                            {
                                                if !ret.errors.is_empty()
                                                    && fn_err_collectors
                                                        .entry(func.id)
                                                        .or_default()
                                                        .add_enum_names(&ret.errors)
                                                {
                                                    changed = true;
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            MirCallee::CapOp { cap_name, op_name } => {
                                let impl_fids = cap_op_impl_fns(program, cap_name, op_name);
                                if impl_fids.is_empty() {
                                    if let Some((_, err_ty)) =
                                        builtin_cap_op_result_ty(cap_name, op_name)
                                    {
                                        if fn_err_collectors
                                            .entry(func.id)
                                            .or_default()
                                            .add_ty(program, &err_ty)
                                        {
                                            changed = true;
                                        }
                                    }
                                } else {
                                    for cid in impl_fids {
                                        if let Some(cf) = program.get_fn(cid) {
                                            if cf.is_fallible {
                                                if let Some(fn_errs) =
                                                    fn_err_collectors.get(&cid).cloned()
                                                {
                                                    if fn_err_collectors
                                                        .entry(func.id)
                                                        .or_default()
                                                        .merge(&fn_errs)
                                                    {
                                                        changed = true;
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }

                let bb_narrow = narrow.get(&bb.id);
                for stmt in &bb.stmts {
                    let MirStmt::Assign(dst, rv) = stmt else {
                        continue;
                    };
                    match rv {
                        Rvalue::WrapResult { is_ok, value } => {
                            if dst.projections.is_empty()
                                && result_locals.contains_key(&(func.id, dst.local))
                            {
                                if let Operand::Copy(p) | Operand::Move(p) = value {
                                    if p.projections.is_empty() {
                                        if let Some(cd) =
                                            call_dual_locals.get(&(func.id, p.local)).cloned()
                                        {
                                            let rinfo = result_locals
                                                .get_mut(&(func.id, dst.local))
                                                .unwrap();
                                            if rinfo.ok.is_none() {
                                                if let Some(ok) = &cd.ok {
                                                    rinfo.ok = Some(ok.clone());
                                                    changed = true;
                                                }
                                            }
                                            if rinfo.errs.merge(&cd.errs) {
                                                changed = true;
                                            }
                                        } else if !*is_ok {
                                            let mut src_errs = ErrCollector::default();
                                            if let Some(ep) =
                                                err_payload_locals.get(&(func.id, p.local))
                                            {
                                                src_errs.merge(ep);
                                            } else {
                                                let pt = &func.locals[p.local.0].ty;
                                                if *pt != Ty::Error {
                                                    src_errs.add_ty(program, pt);
                                                }
                                            }
                                            let rinfo = result_locals
                                                .get_mut(&(func.id, dst.local))
                                                .unwrap();
                                            if rinfo.errs.merge(&src_errs) {
                                                changed = true;
                                            }
                                        } else {
                                            let pt = &func.locals[p.local.0].ty;
                                            if *pt != Ty::Error {
                                                let rinfo = result_locals
                                                    .get_mut(&(func.id, dst.local))
                                                    .unwrap();
                                                if rinfo.ok.is_none() {
                                                    rinfo.ok = Some(normalize_ty_for_rc(pt));
                                                    changed = true;
                                                }
                                            }
                                        }
                                    } else if let Some(pt) =
                                        resolve_place_ty(program, func, p, None, None)
                                    {
                                        let rinfo =
                                            result_locals.get_mut(&(func.id, dst.local)).unwrap();
                                        if *is_ok {
                                            if rinfo.ok.is_none() && pt != Ty::Error {
                                                rinfo.ok = Some(normalize_ty_for_rc(&pt));
                                                changed = true;
                                            }
                                        } else if rinfo.errs.add_ty(program, &pt) {
                                            changed = true;
                                        }
                                    }
                                }
                            }
                        }
                        Rvalue::Use(Operand::Copy(src) | Operand::Move(src)) => {
                            if dst.projections.is_empty() && src.projections.is_empty() {
                                let dst_key = (func.id, dst.local);
                                let src_key = (func.id, src.local);
                                let dst_explicit = match &func.locals[dst.local.0].ty {
                                    Ty::Named { name, args }
                                        if name == "Result" && args.len() >= 2 =>
                                    {
                                        Some((args[0].clone(), args[1].clone()))
                                    }
                                    _ => None,
                                };
                                let src_explicit = match &func.locals[src.local.0].ty {
                                    Ty::Named { name, args }
                                        if name == "Result" && args.len() >= 2 =>
                                    {
                                        Some((args[0].clone(), args[1].clone()))
                                    }
                                    _ => None,
                                };
                                if let Some((ok, err)) = dst_explicit {
                                    if src_explicit.is_none() {
                                        let entry = result_locals.entry(src_key).or_default();
                                        if entry.ok.is_none() {
                                            entry.ok = Some(ok);
                                            changed = true;
                                        }
                                        if entry.errs.add_ty(program, &err) {
                                            changed = true;
                                        }
                                    }
                                } else if let Some((ok, err)) = src_explicit {
                                    let entry = result_locals.entry(dst_key).or_default();
                                    if entry.ok.is_none() {
                                        entry.ok = Some(ok);
                                        changed = true;
                                    }
                                    if entry.errs.add_ty(program, &err) {
                                        changed = true;
                                    }
                                } else if result_locals.contains_key(&src_key)
                                    || result_locals.contains_key(&dst_key)
                                {
                                    let mut merged =
                                        result_locals.get(&src_key).cloned().unwrap_or_default();
                                    if let Some(d) = result_locals.get(&dst_key) {
                                        if merged.ok.is_none() {
                                            merged.ok = d.ok.clone();
                                        }
                                        merged.errs.merge(&d.errs);
                                    }
                                    for key in [src_key, dst_key] {
                                        let prev = result_locals.get(&key);
                                        let needs_update = prev.is_none_or(|p| {
                                            p.ok != merged.ok || p.errs != merged.errs
                                        });
                                        if needs_update {
                                            result_locals.insert(key, merged.clone());
                                            changed = true;
                                        }
                                    }
                                } else if err_payload_locals.contains_key(&src_key)
                                    || err_payload_locals.contains_key(&dst_key)
                                {
                                    let mut merged = err_payload_locals
                                        .get(&src_key)
                                        .cloned()
                                        .unwrap_or_default();
                                    if let Some(d) = err_payload_locals.get(&dst_key) {
                                        merged.merge(d);
                                    }
                                    for (local_id, key) in
                                        [(src.local, src_key), (dst.local, dst_key)]
                                    {
                                        if func.locals[local_id.0].ty == Ty::Error {
                                            let entry = err_payload_locals.entry(key).or_default();
                                            if entry.merge(&merged) {
                                                changed = true;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        Rvalue::Binary(
                            BinaryOp::Eq | BinaryOp::Ne,
                            Operand::Copy(lhs) | Operand::Move(lhs),
                            Operand::Copy(rhs) | Operand::Move(rhs),
                        ) => {
                            if lhs.projections.is_empty() && rhs.projections.is_empty() {
                                let l_key = (func.id, lhs.local);
                                let r_key = (func.id, rhs.local);
                                let l_explicit = is_result_ty(&func.locals[lhs.local.0].ty);
                                let r_explicit = is_result_ty(&func.locals[rhs.local.0].ty);
                                if result_locals.contains_key(&l_key)
                                    || result_locals.contains_key(&r_key)
                                    || l_explicit
                                    || r_explicit
                                {
                                    let mut merged = ResultLocalInfo::default();
                                    for (local_id, key) in [(lhs.local, l_key), (rhs.local, r_key)]
                                    {
                                        if let Ty::Named { name, args } =
                                            &func.locals[local_id.0].ty
                                        {
                                            if name == "Result" && args.len() >= 2 {
                                                if merged.ok.is_none() {
                                                    merged.ok = Some(args[0].clone());
                                                }
                                                merged.errs.add_ty(program, &args[1]);
                                            }
                                        }
                                        if let Some(info) = result_locals.get(&key) {
                                            if merged.ok.is_none() {
                                                merged.ok = info.ok.clone();
                                            }
                                            merged.errs.merge(&info.errs);
                                        }
                                    }
                                    for (is_exp, key) in [(l_explicit, l_key), (r_explicit, r_key)]
                                    {
                                        if !is_exp {
                                            let prev = result_locals.get(&key);
                                            let needs_update = prev.is_none_or(|p| {
                                                p.ok != merged.ok || p.errs != merged.errs
                                            });
                                            if needs_update {
                                                result_locals.insert(key, merged.clone());
                                                changed = true;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        Rvalue::ExtractField {
                            base: Operand::Copy(src) | Operand::Move(src),
                            index: 0,
                        } if src.projections.is_empty() && dst.projections.is_empty() => {
                            let src_key = (func.id, src.local);
                            if let Some(src_info) = result_locals.get(&src_key).cloned() {
                                let dst_ty = &func.locals[dst.local.0].ty;
                                let side = bb_narrow.and_then(|m| m.get(&src.local).copied());
                                match side {
                                    Some(true) => {
                                        if *dst_ty != Ty::Error && src_info.ok.is_none() {
                                            result_locals.get_mut(&src_key).unwrap().ok =
                                                Some(normalize_ty_for_rc(dst_ty));
                                            changed = true;
                                        }
                                    }
                                    Some(false) | None => {
                                        if *dst_ty == Ty::Error {
                                            let ep = err_payload_locals
                                                .entry((func.id, dst.local))
                                                .or_default();
                                            if ep.merge(&src_info.errs) {
                                                changed = true;
                                            }
                                            let ep_snapshot = ep.clone();
                                            if result_locals
                                                .get_mut(&src_key)
                                                .unwrap()
                                                .errs
                                                .merge(&ep_snapshot)
                                            {
                                                changed = true;
                                            }
                                        } else if side == Some(false)
                                            && result_locals
                                                .get_mut(&src_key)
                                                .unwrap()
                                                .errs
                                                .add_ty(program, dst_ty)
                                        {
                                            changed = true;
                                        }
                                    }
                                }
                            } else if let Ty::Named { name, args } = &func.locals[src.local.0].ty {
                                if name == "Result" && args.len() >= 2 {
                                    let dst_ty = &func.locals[dst.local.0].ty;
                                    if *dst_ty == Ty::Error {
                                        let ep = err_payload_locals
                                            .entry((func.id, dst.local))
                                            .or_default();
                                        if ep.add_ty(program, &args[1]) {
                                            changed = true;
                                        }
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }

                if let Terminator::Fail(op) = &bb.terminator {
                    if func.is_fallible && !is_result_ty(&func.ret_ty) {
                        let mut fail_errs = ErrCollector::default();
                        match op {
                            Operand::Copy(p) | Operand::Move(p) if p.projections.is_empty() => {
                                if let Some(cd) = call_dual_locals.get(&(func.id, p.local)) {
                                    fail_errs.merge(&cd.errs);
                                } else if let Some(ep) = err_payload_locals.get(&(func.id, p.local))
                                {
                                    fail_errs.merge(ep);
                                } else {
                                    let pt = &func.locals[p.local.0].ty;
                                    if *pt != Ty::Error {
                                        fail_errs.add_ty(program, pt);
                                    }
                                }
                            }
                            Operand::Copy(p) | Operand::Move(p) => {
                                if let Some(pt) = resolve_place_ty(program, func, p, None, None) {
                                    fail_errs.add_ty(program, &pt);
                                }
                            }
                            Operand::Const(c) => {
                                if let Some(ct) = mir_const_ty(program, c, None) {
                                    fail_errs.add_ty(program, &ct);
                                }
                            }
                        }
                        if fn_err_collectors
                            .entry(func.id)
                            .or_default()
                            .merge(&fail_errs)
                        {
                            changed = true;
                        }
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }

    let mut fn_err_tys = BTreeMap::new();
    for func in &program.fns {
        if func.is_fallible {
            if let Ty::Named { name, args } = &func.ret_ty {
                if name == "Result" && args.len() >= 2 {
                    fn_err_tys.insert(func.id, args[1].clone());
                    continue;
                }
            }
            let err_ty = fn_err_collectors
                .get(&func.id)
                .map(ErrCollector::to_ty)
                .unwrap_or(Ty::Prim(PrimTy::Unit));
            fn_err_tys.insert(func.id, err_ty);
        }
    }

    let mut effective_local_tys = BTreeMap::new();
    for ((fn_id, local_id), info) in &result_locals {
        let fallback_ok = program
            .get_fn(*fn_id)
            .and_then(|f| f.locals.get(local_id.0))
            .map(|l| &l.ty)
            .filter(|t| **t != Ty::Error)
            .map(normalize_ty_for_rc)
            .unwrap_or(Ty::Prim(PrimTy::Unit));
        let ok_ty = info.ok.clone().unwrap_or(fallback_ok);
        let err_ty = info.errs.to_ty();
        effective_local_tys.insert(
            (*fn_id, *local_id),
            Ty::Named {
                name: "Result".into(),
                args: vec![ok_ty, err_ty],
            },
        );
    }
    for ((fn_id, local_id), errs) in &err_payload_locals {
        effective_local_tys.insert((*fn_id, *local_id), errs.to_ty());
    }

    let mut call_dual_err_tys = BTreeMap::new();
    for ((fn_id, local_id), cd) in &call_dual_locals {
        let err_ty = if !cd.errs.enums.is_empty() || cd.errs.other.is_some() {
            cd.errs.to_ty()
        } else if let Some(cid) = cd.callee_fn_id {
            fn_err_tys
                .get(&cid)
                .cloned()
                .unwrap_or(Ty::Prim(PrimTy::Unit))
        } else {
            Ty::Prim(PrimTy::Unit)
        };
        call_dual_err_tys.insert((*fn_id, *local_id), err_ty);
    }

    ProgramTypeInfo {
        fn_err_tys,
        effective_local_tys,
        call_dual_err_tys,
    }
}

/// Analyzes every function in `program` and returns a deterministic map of [`FnRcPlan`]s.
pub fn analyze_program_rc(
    program: &MirProgram,
    types: &CTypeRegistry,
) -> BTreeMap<MirFnId, FnRcPlan> {
    let type_info = infer_program_type_info(program);
    analyze_program_rc_with_types(program, types, &type_info)
}

pub(crate) fn analyze_program_rc_with_types(
    program: &MirProgram,
    types: &CTypeRegistry,
    type_info: &ProgramTypeInfo,
) -> BTreeMap<MirFnId, FnRcPlan> {
    analyze_program_rc_with_types_and_mode(program, types, type_info, ContractMode::All)
}

pub(crate) fn analyze_program_rc_with_types_and_mode(
    program: &MirProgram,
    types: &CTypeRegistry,
    type_info: &ProgramTypeInfo,
    contract_mode: ContractMode,
) -> BTreeMap<MirFnId, FnRcPlan> {
    program
        .fns
        .iter()
        .map(|func| {
            let overrides: BTreeMap<LocalId, Ty> = func
                .locals
                .iter()
                .filter_map(|l| {
                    type_info
                        .effective_local_tys
                        .get(&(func.id, l.id))
                        .map(|t| (l.id, t.clone()))
                })
                .collect();
            let dual_errs: BTreeMap<LocalId, Ty> = func
                .locals
                .iter()
                .filter_map(|l| {
                    type_info
                        .call_dual_err_tys
                        .get(&(func.id, l.id))
                        .map(|t| (l.id, t.clone()))
                })
                .collect();
            (
                func.id,
                analyze_fn_rc_with_overrides(
                    program,
                    func,
                    types,
                    &overrides,
                    &dual_errs,
                    &type_info.fn_err_tys,
                    contract_mode,
                ),
            )
        })
        .collect()
}

/// Performs Perceus backward liveness, forward drop-aware initialization, and FBIP reuse
/// analysis on `func` within `program`.
///
/// Pure `Copy` / non-`Alloc` functions with no RC locals take the fast path and return
/// `total_rc_ops == 0` with an empty block map.
pub fn analyze_fn_rc(program: &MirProgram, func: &MirFn, types: &CTypeRegistry) -> FnRcPlan {
    let empty = BTreeMap::new();
    analyze_fn_rc_with_overrides(
        program,
        func,
        types,
        &empty,
        &empty,
        &BTreeMap::new(),
        ContractMode::All,
    )
}

fn effective_fn_local_ty<'a>(
    func: &'a MirFn,
    local: LocalId,
    overrides: &'a BTreeMap<LocalId, Ty>,
) -> &'a Ty {
    overrides.get(&local).unwrap_or(&func.locals[local.0].ty)
}

fn analyze_fn_rc_with_overrides(
    program: &MirProgram,
    func: &MirFn,
    types: &CTypeRegistry,
    local_overrides: &BTreeMap<LocalId, Ty>,
    call_dual_errs: &BTreeMap<LocalId, Ty>,
    fn_err_tys: &BTreeMap<MirFnId, Ty>,
    contract_mode: ContractMode,
) -> FnRcPlan {
    let _ = ret_errors_to_ty;
    let borrow_params: BTreeSet<LocalId> = func
        .params
        .iter()
        .filter(|p| p.mode == ParamMode::Borrow && types.rc_kind(&p.ty) != RcKind::Copy)
        .map(|p| p.local)
        .collect();

    let inout_params: BTreeSet<LocalId> = func
        .params
        .iter()
        .filter(|p| p.mode == ParamMode::Inout && types.rc_kind(&p.ty) != RcKind::Copy)
        .map(|p| p.local)
        .collect();

    let caller_owned_params: BTreeSet<LocalId> =
        borrow_params.union(&inout_params).copied().collect();

    let managed_locals: BTreeSet<LocalId> = func
        .locals
        .iter()
        .filter(|l| {
            let ty = effective_fn_local_ty(func, l.id, local_overrides);
            let dual_non_copy = call_dual_errs
                .get(&l.id)
                .is_some_and(|et| types.rc_kind(et) != RcKind::Copy);
            (types.rc_kind(ty) != RcKind::Copy || dual_non_copy)
                && !caller_owned_params.contains(&l.id)
        })
        .map(|l| l.id)
        .collect();

    let rc_locals: BTreeSet<LocalId> = managed_locals
        .union(&caller_owned_params)
        .copied()
        .collect();

    let has_proj_rc = func.locals.iter().any(|l| {
        let mut seen = BTreeSet::new();
        let ty = effective_fn_local_ty(func, l.id, local_overrides);
        may_contain_rc_via_proj(program, ty, types, &mut seen)
    });

    if rc_locals.is_empty() && !has_proj_rc {
        return FnRcPlan {
            fn_id: func.id,
            managed_locals,
            blocks: BTreeMap::new(),
            total_rc_ops: 0,
        };
    }

    let take_params: BTreeSet<LocalId> = func
        .params
        .iter()
        .filter(|p| p.mode == ParamMode::Take && managed_locals.contains(&p.local))
        .map(|p| p.local)
        .collect();

    let n_blocks = func.blocks.len();
    let mut live_in: Vec<BTreeSet<LocalId>> = vec![BTreeSet::new(); n_blocks];
    let mut live_out: Vec<BTreeSet<LocalId>> = vec![BTreeSet::new(); n_blocks];

    let borrow_deps = compute_borrow_deps(program, func, &managed_locals, local_overrides);
    let (ensure_take_borrows, onfail_take_borrows) = if contract_mode == ContractMode::All {
        (
            collect_postcond_used_take_params(program, func, &func.ensures, &take_params),
            collect_postcond_used_take_params(program, func, &func.onfails, &take_params),
        )
    } else {
        (Vec::new(), Vec::new())
    };

    // Precompute per-block statement/terminator effects and successor lists.
    let cap_inout_borrows = compute_fn_cap_inout_borrows(func);
    let mut block_stmt_effects: Vec<Vec<Effects>> = func
        .blocks
        .iter()
        .map(|bb| {
            bb.stmts
                .iter()
                .map(|s| {
                    collect_stmt_effects(
                        program,
                        func,
                        s,
                        &rc_locals,
                        types,
                        local_overrides,
                        &borrow_deps,
                    )
                })
                .collect()
        })
        .collect();
    for ((bb_idx, stmt_idx), locals) in &cap_inout_borrows.pop_borrows {
        if let Some(eff) = block_stmt_effects
            .get_mut(*bb_idx)
            .and_then(|v| v.get_mut(*stmt_idx))
        {
            let mut extra = BTreeSet::new();
            for &local in locals {
                if rc_locals.contains(&local) && !eff.reads.iter().any(|r| r.local == local) {
                    eff.reads.push(ReadAccess {
                        local,
                        kind: ReadKind::Borrow,
                    });
                    extra.insert(local);
                }
            }
            if !extra.is_empty() {
                extend_reads_with_borrow_deps(&extra, &rc_locals, &borrow_deps, &mut eff.reads);
            }
        }
    }
    let mut block_term_effects: Vec<Effects> = func
        .blocks
        .iter()
        .map(|bb| {
            collect_term_effects(
                program,
                func,
                &bb.terminator,
                &rc_locals,
                types,
                local_overrides,
                fn_err_tys,
                &borrow_deps,
                &ensure_take_borrows,
                &onfail_take_borrows,
            )
        })
        .collect();
    for (bb_idx, locals) in &cap_inout_borrows.term_borrows {
        if let (Some(bb), Some(eff)) = (
            func.blocks.get(*bb_idx),
            block_term_effects.get_mut(*bb_idx),
        ) {
            if matches!(
                bb.terminator,
                Terminator::Return(_)
                    | Terminator::Fail(_)
                    | Terminator::Call {
                        unwind_fail_bb: None,
                        ..
                    }
            ) {
                let mut extra = BTreeSet::new();
                for &local in locals {
                    if rc_locals.contains(&local) && !eff.reads.iter().any(|r| r.local == local) {
                        eff.reads.push(ReadAccess {
                            local,
                            kind: ReadKind::Borrow,
                        });
                        extra.insert(local);
                    }
                }
                if !extra.is_empty() {
                    extend_reads_with_borrow_deps(&extra, &rc_locals, &borrow_deps, &mut eff.reads);
                }
            }
        }
    }
    let block_succs: Vec<Vec<BlockId>> = func
        .blocks
        .iter()
        .map(|bb| unique_successors(&bb.terminator))
        .collect();

    // 1. Backward dataflow liveness over `managed_locals`.
    // `borrow_params` and `inout_params` are caller-owned and never dropped on dead paths,
    // so only `managed_locals` participate in liveness sets.
    loop {
        let mut changed = false;
        for bb_idx in (0..n_blocks).rev() {
            let mut out = BTreeSet::new();
            for succ in &block_succs[bb_idx] {
                if let Some(succ_in) = live_in.get(succ.0) {
                    out.extend(succ_in.iter().copied());
                }
            }
            live_out[bb_idx] = out.clone();

            let mut live = out;
            apply_effects_backward(&block_term_effects[bb_idx], &managed_locals, &mut live);
            for eff in block_stmt_effects[bb_idx].iter().rev() {
                apply_effects_backward(eff, &managed_locals, &mut live);
            }

            if live != live_in[bb_idx] {
                live_in[bb_idx] = live;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    // Compute per-statement `live_after` snapshots for every block.
    let mut live_after_stmts: Vec<Vec<BTreeSet<LocalId>>> = Vec::with_capacity(n_blocks);
    for bb_idx in 0..n_blocks {
        let mut live = live_out[bb_idx].clone();
        apply_effects_backward(&block_term_effects[bb_idx], &managed_locals, &mut live);
        let stmt_count = func.blocks[bb_idx].stmts.len();
        let mut afters = vec![BTreeSet::new(); stmt_count];
        for i in (0..stmt_count).rev() {
            afters[i] = live.clone();
            apply_effects_backward(&block_stmt_effects[bb_idx][i], &managed_locals, &mut live);
        }
        live_after_stmts.push(afters);
    }

    // Determine unused `take` parameters at `bb0` entry, and check whether stmt[0] can
    // directly `ResetReuse` an unused `take` parameter instead of dropping it at entry.
    let entry = func.entry_block().0;
    let mut entry_drop_params: BTreeSet<LocalId> = BTreeSet::new();
    let mut entry_reuse_params: BTreeSet<LocalId> = BTreeSet::new();
    if entry < n_blocks {
        for &p in &take_params {
            if !live_in[entry].contains(&p) {
                let reused_by_stmt0 = block_stmt_effects[entry].first().is_some_and(|eff0| {
                    eff0.def == Some(p) && eff0.is_ctor && !eff0.reads.iter().any(|r| r.local == p)
                });
                if reused_by_stmt0 {
                    entry_reuse_params.insert(p);
                } else {
                    entry_drop_params.insert(p);
                }
            }
        }
    }

    // 2. Forward drop-aware may-init dataflow over reachable blocks (for `managed_locals`).
    let mut may_init_in: Vec<BTreeSet<LocalId>> = vec![BTreeSet::new(); n_blocks];
    let mut reachable: Vec<bool> = vec![false; n_blocks];
    if entry < n_blocks {
        reachable[entry] = true;
        may_init_in[entry] = take_params
            .difference(&entry_drop_params)
            .copied()
            .collect();
    }

    loop {
        let mut changed = false;
        for bb_idx in 0..n_blocks {
            if !reachable[bb_idx] {
                continue;
            }
            let bb = &func.blocks[bb_idx];
            let mut init = may_init_in[bb_idx].clone();

            for (i, _stmt) in bb.stmts.iter().enumerate() {
                let eff = &block_stmt_effects[bb_idx][i];
                let live_after = &live_after_stmts[bb_idx][i];
                let mut live_for_rhs = live_after.clone();
                if let Some(d) = eff.def {
                    live_for_rhs.remove(&d);
                }
                let outcome = analyze_reads(&eff.reads, &live_for_rhs, &caller_owned_params);
                for l in &outcome.consumed_last_use {
                    init.remove(l);
                }
                for l in &outcome.dead_borrows {
                    init.remove(l);
                }
                if let Some(dst) = eff.def {
                    if managed_locals.contains(&dst) {
                        if live_after.contains(&dst) {
                            init.insert(dst);
                        } else {
                            init.remove(&dst);
                        }
                    }
                }
            }

            let term_eff = &block_term_effects[bb_idx];
            let mut live_for_term_reads = live_out[bb_idx].clone();
            if let Some(d) = term_eff.def {
                live_for_term_reads.remove(&d);
            }
            let term_outcome =
                analyze_reads(&term_eff.reads, &live_for_term_reads, &caller_owned_params);
            let mut init_after_term_reads = init.clone();
            for l in &term_outcome.consumed_last_use {
                init_after_term_reads.remove(l);
            }
            if let Some(dst) = term_eff.def {
                if managed_locals.contains(&dst) {
                    // Overwritten on all outgoing edges (`next_bb` and `unwind_fail_bb`) or
                    // dropped/DropOld'd before the call.
                    init_after_term_reads.remove(&dst);
                }
            }

            for &succ in &block_succs[bb_idx] {
                if succ.0 >= n_blocks {
                    continue;
                }
                let mut succ_init = init_after_term_reads.clone();
                if let Terminator::Call { dst, .. } = &bb.terminator {
                    // Per `faro-mir/src/interp.rs`, `Call` writes `dst` on both `next_bb`
                    // and `unwind_fail_bb`.
                    if dst.projections.is_empty() && managed_locals.contains(&dst.local) {
                        succ_init.insert(dst.local);
                    }
                }
                let entering: BTreeSet<LocalId> =
                    succ_init.intersection(&live_in[succ.0]).copied().collect();

                if !reachable[succ.0] {
                    reachable[succ.0] = true;
                    may_init_in[succ.0] = entering;
                    changed = true;
                } else {
                    let prev_len = may_init_in[succ.0].len();
                    may_init_in[succ.0].extend(entering);
                    if may_init_in[succ.0].len() != prev_len {
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }

    // 3. Emit exact per-block RC actions.
    let mut blocks: BTreeMap<BlockId, BlockRcPlan> = BTreeMap::new();
    let mut total_rc_ops = 0usize;

    for (bb_idx, bb) in func.blocks.iter().enumerate() {
        let mut plan = BlockRcPlan::default();
        let mut init = if reachable[bb_idx] {
            may_init_in[bb_idx].clone()
        } else {
            BTreeSet::new()
        };

        let mut entry_drops: Vec<RcOp> = if bb_idx == entry {
            entry_drop_params.iter().copied().map(RcOp::Drop).collect()
        } else {
            Vec::new()
        };

        for (i, _stmt) in bb.stmts.iter().enumerate() {
            let eff = &block_stmt_effects[bb_idx][i];
            let live_after = &live_after_stmts[bb_idx][i];
            let mut live_for_rhs = live_after.clone();
            if let Some(d) = eff.def {
                live_for_rhs.remove(&d);
            }
            let outcome = analyze_reads(&eff.reads, &live_for_rhs, &caller_owned_params);

            let mut before = Vec::new();
            if i == 0 && !entry_drops.is_empty() {
                before.append(&mut entry_drops);
            }
            for &dup_local in outcome.dups_rev.iter().rev() {
                before.push(RcOp::Dup(dup_local));
            }
            for dup_place in &eff.dup_places {
                before.push(RcOp::DupPlace(dup_place.clone()));
            }

            let mut drop_old_dst: Option<LocalId> = None;
            let mut drop_old_proj: Option<Place> = None;
            if let Some(dst) = eff.def {
                if managed_locals.contains(&dst) {
                    let overwrite_live =
                        init.contains(&dst) && !outcome.consumed_last_use.contains(&dst);
                    if overwrite_live {
                        if outcome.borrowed_any.contains(&dst) {
                            drop_old_dst = Some(dst);
                        } else if eff.is_ctor && !outcome.consumed_any.contains(&dst) {
                            before.push(RcOp::ResetReuse { src: dst, dst });
                        } else {
                            before.push(RcOp::Drop(dst));
                        }
                    }
                } else if inout_params.contains(&dst) {
                    if outcome.borrowed_any.contains(&dst) {
                        drop_old_dst = Some(dst);
                    } else {
                        before.push(RcOp::Drop(dst));
                    }
                }
            } else if let Some(proj_place) = &eff.def_proj {
                if eff.def_proj_reads_base || outcome.consumed_any.contains(&proj_place.local) {
                    drop_old_proj = Some(proj_place.clone());
                } else {
                    before.push(RcOp::DropPlace(proj_place.clone()));
                }
            }

            if !before.is_empty() {
                total_rc_ops += before.len();
                plan.before_stmt.insert(i, before);
            }

            let mut after: Vec<RcOp> = Vec::new();
            let dst_stays_alive = eff.def.is_some_and(|dst| {
                inout_params.contains(&dst)
                    || (managed_locals.contains(&dst) && live_after.contains(&dst))
            });
            // For `ExtractField` / projected `Place` reads into an RC-managed `dst`:
            // duplicate `dst` FIRST before dropping `DropOld(dst)` or dead aggregate bases.
            if eff.extracts_into_rc_dst && dst_stays_alive {
                if let Some(dst) = eff.def {
                    after.push(RcOp::Dup(dst));
                }
            }
            if let Some(old_dst) = drop_old_dst {
                after.push(RcOp::DropOld(old_dst));
            }
            if let Some(old_proj) = drop_old_proj {
                after.push(RcOp::DropOldPlace(old_proj));
            }

            let mut after_drop_locals: BTreeSet<LocalId> = BTreeSet::new();
            for &l in &outcome.dead_borrows {
                if init.contains(&l) && eff.def != Some(l) {
                    after_drop_locals.insert(l);
                }
            }
            if let Some(dst) = eff.def {
                if managed_locals.contains(&dst)
                    && !live_after.contains(&dst)
                    && !eff.extracts_into_rc_dst
                {
                    after_drop_locals.insert(dst);
                }
            }
            for l in after_drop_locals {
                after.push(RcOp::Drop(l));
            }

            if !after.is_empty() {
                total_rc_ops += after.len();
                plan.after_stmt.insert(i, after);
            }

            for l in &outcome.consumed_last_use {
                init.remove(l);
            }
            for l in &outcome.dead_borrows {
                init.remove(l);
            }
            if let Some(dst) = eff.def {
                if managed_locals.contains(&dst) {
                    if live_after.contains(&dst) {
                        init.insert(dst);
                    } else {
                        init.remove(&dst);
                    }
                }
            }
        }

        // Terminator RC actions & edge drops.
        let term_eff = &block_term_effects[bb_idx];
        let mut live_for_term_reads = live_out[bb_idx].clone();
        if let Some(d) = term_eff.def {
            live_for_term_reads.remove(&d);
        }
        let term_outcome =
            analyze_reads(&term_eff.reads, &live_for_term_reads, &caller_owned_params);

        if !entry_drops.is_empty() {
            plan.before_term.append(&mut entry_drops);
        }
        for &dup_local in term_outcome.dups_rev.iter().rev() {
            plan.before_term.push(RcOp::Dup(dup_local));
        }
        for dup_place in &term_eff.dup_places {
            plan.before_term.push(RcOp::DupPlace(dup_place.clone()));
        }

        let mut init_after_term_reads = init.clone();
        for l in &term_outcome.consumed_last_use {
            init_after_term_reads.remove(l);
        }

        if let Terminator::Call { dst, .. } = &bb.terminator {
            if dst.projections.is_empty() {
                let dst_local = dst.local;
                if managed_locals.contains(&dst_local) {
                    if init.contains(&dst_local)
                        && !term_outcome.consumed_last_use.contains(&dst_local)
                    {
                        if term_outcome.borrowed_any.contains(&dst_local) {
                            plan.before_term.push(RcOp::DropOld(dst_local));
                        } else {
                            plan.before_term.push(RcOp::Drop(dst_local));
                        }
                    }
                    init_after_term_reads.remove(&dst_local);
                } else if inout_params.contains(&dst_local) {
                    if term_outcome.borrowed_any.contains(&dst_local) {
                        plan.before_term.push(RcOp::DropOld(dst_local));
                    } else {
                        plan.before_term.push(RcOp::Drop(dst_local));
                    }
                }
            } else if let Some(proj_place) = &term_eff.def_proj {
                if term_eff.def_proj_reads_base
                    || term_outcome.consumed_any.contains(&proj_place.local)
                {
                    plan.before_term
                        .push(RcOp::DropOldPlace(proj_place.clone()));
                } else {
                    plan.before_term.push(RcOp::DropPlace(proj_place.clone()));
                }
            }
        }

        if let Terminator::Call {
            callee,
            dst,
            unwind_fail_bb: None,
            ..
        } = &bb.terminator
        {
            if reachable[bb_idx]
                && func.is_fallible
                && !resolve_place_ty(program, func, dst, Some(local_overrides), Some(fn_err_tys))
                    .is_some_and(|t| is_result_ty(&t))
            {
                let callee_is_fallible = match callee {
                    MirCallee::Fn(cid)
                    | MirCallee::Indirect(Operand::Const(MirConst::FnRef(cid))) => {
                        program.get_fn(*cid).is_some_and(|cf| cf.is_fallible)
                    }
                    MirCallee::Indirect(op) => {
                        matches!(
                            operand_ty(program, func, op, Some(local_overrides), Some(fn_err_tys)),
                            Some(Ty::Fn { ret, .. }) if !ret.errors.is_empty()
                        )
                    }
                    MirCallee::Builtin { target, method } => matches!(
                        (target.as_str(), method.as_str()),
                        ("Vec", "try_push") | ("Shared", "try_new")
                    ),
                    MirCallee::CapOp { cap_name, op_name } => {
                        let impl_fids = cap_op_impl_fns(program, cap_name, op_name);
                        if impl_fids.is_empty() {
                            builtin_cap_op_result_ty(cap_name, op_name).is_some()
                        } else {
                            impl_fids
                                .into_iter()
                                .any(|cid| program.get_fn(cid).is_some_and(|cf| cf.is_fallible))
                        }
                    }
                };
                if callee_is_fallible && !init_after_term_reads.is_empty() {
                    plan.auto_propagate_drops = init_after_term_reads.iter().copied().collect();
                    total_rc_ops += plan.auto_propagate_drops.len();
                }
            }
        }

        if let Terminator::Return(_) | Terminator::Fail(_) = &bb.terminator {
            if reachable[bb_idx] {
                let mut after_drops: BTreeSet<LocalId> = BTreeSet::new();
                for &l in &term_outcome.dead_borrows {
                    if init.contains(&l) {
                        after_drops.insert(l);
                    }
                }
                if !after_drops.is_empty() {
                    plan.after_term_drops = after_drops.into_iter().collect();
                    total_rc_ops += plan.after_term_drops.len();
                }
            }
        }

        total_rc_ops += plan.before_term.len();

        if reachable[bb_idx] {
            for &succ in &block_succs[bb_idx] {
                if succ.0 >= n_blocks {
                    continue;
                }
                let mut succ_init = init_after_term_reads.clone();
                if let Terminator::Call { dst, .. } = &bb.terminator {
                    if dst.projections.is_empty() && managed_locals.contains(&dst.local) {
                        succ_init.insert(dst.local);
                    }
                }
                let drops: Vec<LocalId> = succ_init
                    .into_iter()
                    .filter(|l| !live_in[succ.0].contains(l))
                    .collect();
                if !drops.is_empty() {
                    total_rc_ops += drops.len();
                    plan.edge_drops.insert(succ, drops);
                }
            }
        }

        blocks.insert(bb.id, plan);
    }

    FnRcPlan {
        fn_id: func.id,
        managed_locals,
        blocks,
        total_rc_ops,
    }
}

struct ReadOutcome {
    dups_rev: Vec<LocalId>,
    consumed_last_use: BTreeSet<LocalId>,
    consumed_any: BTreeSet<LocalId>,
    dead_borrows: BTreeSet<LocalId>,
    borrowed_any: BTreeSet<LocalId>,
}

fn analyze_reads(
    reads: &[ReadAccess],
    live_after: &BTreeSet<LocalId>,
    caller_owned_params: &BTreeSet<LocalId>,
) -> ReadOutcome {
    let mut live = live_after.clone();
    let mut dups_rev = Vec::new();
    let mut consumed_last_use = BTreeSet::new();
    let mut consumed_any = BTreeSet::new();
    let mut dead_borrows = BTreeSet::new();
    let mut borrowed_any = BTreeSet::new();

    for read in reads.iter().rev() {
        if caller_owned_params.contains(&read.local) {
            match read.kind {
                ReadKind::Consume => {
                    consumed_any.insert(read.local);
                    dups_rev.push(read.local);
                }
                ReadKind::Borrow => {
                    borrowed_any.insert(read.local);
                }
            }
            continue;
        }

        match read.kind {
            ReadKind::Consume => {
                consumed_any.insert(read.local);
                if live.contains(&read.local) {
                    dups_rev.push(read.local);
                } else {
                    consumed_last_use.insert(read.local);
                    live.insert(read.local);
                }
            }
            ReadKind::Borrow => {
                borrowed_any.insert(read.local);
                if !live.contains(&read.local) {
                    dead_borrows.insert(read.local);
                    live.insert(read.local);
                }
            }
        }
    }

    ReadOutcome {
        dups_rev,
        consumed_last_use,
        consumed_any,
        dead_borrows,
        borrowed_any,
    }
}

fn apply_effects_backward(
    eff: &Effects,
    managed_locals: &BTreeSet<LocalId>,
    live: &mut BTreeSet<LocalId>,
) {
    if let Some(d) = eff.def {
        if managed_locals.contains(&d) {
            live.remove(&d);
        }
    }
    for r in &eff.reads {
        if managed_locals.contains(&r.local) {
            live.insert(r.local);
        }
    }
}

fn unique_successors(term: &Terminator) -> Vec<BlockId> {
    let mut out = Vec::new();
    match term {
        Terminator::Goto(t) => out.push(*t),
        Terminator::Branch {
            then_bb, else_bb, ..
        } => {
            out.push(*then_bb);
            if *else_bb != *then_bb {
                out.push(*else_bb);
            }
        }
        Terminator::Call {
            next_bb,
            unwind_fail_bb,
            ..
        } => {
            out.push(*next_bb);
            if let Some(u) = unwind_fail_bb {
                if *u != *next_bb {
                    out.push(*u);
                }
            }
        }
        Terminator::Return(_)
        | Terminator::Fail(_)
        | Terminator::Trap { .. }
        | Terminator::Unreachable => {}
    }
    out
}

fn is_borrowing_view_ty(program: &MirProgram, ty: &Ty, seen: &mut BTreeSet<String>) -> bool {
    match ty {
        Ty::Named { name, args } => match name.as_str() {
            "Slice" | "MutSlice" | "StaticSlice" | "Ref" | "MutRef" => true,
            "Option" => args
                .first()
                .is_some_and(|inner| is_borrowing_view_ty(program, inner, seen)),
            _ => {
                if !seen.insert(name.clone()) {
                    return false;
                }
                let res = program.structs.get(name).is_some_and(|sdef| {
                    sdef.fields
                        .iter()
                        .any(|(_, fty)| is_borrowing_view_ty(program, fty, seen))
                }) || program.enum_payloads.get(name).is_some_and(|payloads| {
                    payloads.values().any(|ptys| {
                        ptys.iter()
                            .any(|pty| is_borrowing_view_ty(program, pty, seen))
                    })
                });
                seen.remove(name);
                res
            }
        },
        Ty::Tuple(elems) => elems.iter().any(|e| is_borrowing_view_ty(program, e, seen)),
        Ty::Array(elem, _) => is_borrowing_view_ty(program, elem, seen),
        _ => false,
    }
}

fn is_borrowing_builtin(target: &str, method: &str) -> bool {
    matches!(
        (target, method),
        ("str" | "String", "bytes" | "as_bytes")
            | ("Vec", "as_slice" | "as_mut_slice" | "at" | "at_mut" | "get")
            | ("Map", "get")
            | ("Store", "get" | "get_mut")
            | ("Shared", "get")
            | (
                "Slice" | "MutSlice",
                "slice" | "as_slice" | "at" | "at_mut" | "split_at" | "get"
            )
    )
}

fn collect_operand_base_locals(op: &Operand, out: &mut Vec<LocalId>) {
    if let Operand::Copy(p) | Operand::Move(p) = op {
        out.push(p.local);
    }
}

fn compute_borrow_deps(
    program: &MirProgram,
    func: &MirFn,
    managed_locals: &BTreeSet<LocalId>,
    local_overrides: &BTreeMap<LocalId, Ty>,
) -> BTreeMap<LocalId, BTreeSet<LocalId>> {
    let mut deps: BTreeMap<LocalId, BTreeSet<LocalId>> = BTreeMap::new();
    if managed_locals.is_empty() {
        return deps;
    }

    let add_dep =
        |deps: &mut BTreeMap<LocalId, BTreeSet<LocalId>>, dst: LocalId, src: LocalId| -> bool {
            let mut to_add = BTreeSet::new();
            if managed_locals.contains(&src) {
                to_add.insert(src);
            }
            if let Some(src_deps) = deps.get(&src) {
                to_add.extend(src_deps.iter().copied());
            }
            if to_add.is_empty() {
                return false;
            }
            let entry = deps.entry(dst).or_default();
            let prev = entry.len();
            entry.extend(to_add);
            entry.len() != prev
        };

    loop {
        let mut changed = false;
        for bb in &func.blocks {
            for stmt in &bb.stmts {
                let MirStmt::Assign(dst, rv) = stmt else {
                    continue;
                };
                if !dst.projections.is_empty() {
                    continue;
                }
                let dst_ty = effective_fn_local_ty(func, dst.local, local_overrides);
                let mut seen = BTreeSet::new();
                if !is_borrowing_view_ty(program, dst_ty, &mut seen) {
                    continue;
                }
                let mut srcs = Vec::new();
                match rv {
                    Rvalue::Use(op)
                    | Rvalue::ExtractField { base: op, .. }
                    | Rvalue::WrapOption(Some(op)) => collect_operand_base_locals(op, &mut srcs),
                    Rvalue::Tuple(ops) => {
                        for op in ops {
                            collect_operand_base_locals(op, &mut srcs);
                        }
                    }
                    Rvalue::PlaceRef { place, .. } => srcs.push(place.local),
                    _ => {}
                }
                for src in srcs {
                    if add_dep(&mut deps, dst.local, src) {
                        changed = true;
                    }
                }
            }
            if let Terminator::Call {
                callee: MirCallee::Builtin { target, method },
                args,
                dst,
                ..
            } = &bb.terminator
            {
                if dst.projections.is_empty() && is_borrowing_builtin(target, method) {
                    let dst_ty = effective_fn_local_ty(func, dst.local, local_overrides);
                    let mut seen = BTreeSet::new();
                    if is_borrowing_view_ty(program, dst_ty, &mut seen) {
                        if let Some(arg0) = args.first() {
                            if let Some(ip) = &arg0.inout_place {
                                if add_dep(&mut deps, dst.local, ip.local) {
                                    changed = true;
                                }
                            } else if let Operand::Copy(p) | Operand::Move(p) = &arg0.operand {
                                if add_dep(&mut deps, dst.local, p.local) {
                                    changed = true;
                                }
                            }
                        }
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
    deps
}

#[derive(Default)]
struct CapInoutBorrows {
    pop_borrows: BTreeMap<(usize, usize), BTreeSet<LocalId>>,
    term_borrows: BTreeMap<usize, BTreeSet<LocalId>>,
}

type CapInoutStack = Vec<(usize, usize, Option<LocalId>)>;

fn compute_fn_cap_inout_borrows(func: &MirFn) -> CapInoutBorrows {
    let mut out = CapInoutBorrows::default();
    let has_push_cap = func.blocks.iter().any(|bb| {
        bb.stmts
            .iter()
            .any(|s| matches!(s, MirStmt::PushCap { .. }))
    });
    if func.blocks.is_empty() || !has_push_cap {
        return out;
    }

    let mut visited: BTreeSet<(usize, CapInoutStack)> = BTreeSet::new();
    let mut queue: VecDeque<(usize, CapInoutStack)> = VecDeque::new();
    visited.insert((0, Vec::new()));
    queue.push_back((0, Vec::new()));

    while let Some((bb_idx, mut stack)) = queue.pop_front() {
        let Some(bb) = func.blocks.get(bb_idx) else {
            continue;
        };
        for (stmt_idx, stmt) in bb.stmts.iter().enumerate() {
            match stmt {
                MirStmt::PushCap { inout_place, .. } => {
                    let entry = (bb_idx, stmt_idx, inout_place.as_ref().map(|p| p.local));
                    if !stack.contains(&entry) {
                        stack.push(entry);
                    }
                }
                MirStmt::PopCap => {
                    if let Some((_, _, Some(base_local))) = stack.pop() {
                        out.pop_borrows
                            .entry((bb_idx, stmt_idx))
                            .or_default()
                            .insert(base_local);
                    }
                }
                _ => {}
            }
        }
        for (_, _, opt_local) in &stack {
            if let Some(base_local) = opt_local {
                out.term_borrows
                    .entry(bb_idx)
                    .or_default()
                    .insert(*base_local);
            }
        }
        for succ in unique_successors(&bb.terminator) {
            if succ.0 < func.blocks.len() && visited.insert((succ.0, stack.clone())) {
                queue.push_back((succ.0, stack.clone()));
            }
        }
    }
    out
}

fn extend_reads_with_borrow_deps(
    read_locals: &BTreeSet<LocalId>,
    rc_locals: &BTreeSet<LocalId>,
    borrow_deps: &BTreeMap<LocalId, BTreeSet<LocalId>>,
    reads: &mut Vec<ReadAccess>,
) {
    for &l in read_locals {
        if let Some(owners) = borrow_deps.get(&l) {
            for &owner in owners {
                if rc_locals.contains(&owner) && !read_locals.contains(&owner) {
                    reads.push(ReadAccess {
                        local: owner,
                        kind: ReadKind::Borrow,
                    });
                }
            }
        }
    }
}

fn collect_stmt_effects(
    program: &MirProgram,
    func: &MirFn,
    stmt: &MirStmt,
    rc_locals: &BTreeSet<LocalId>,
    types: &CTypeRegistry,
    local_overrides: &BTreeMap<LocalId, Ty>,
    borrow_deps: &BTreeMap<LocalId, BTreeSet<LocalId>>,
) -> Effects {
    let mut eff = Effects::default();
    let mut read_locals = BTreeSet::new();
    let mut ctx = CollectCtx {
        program,
        func,
        rc_locals,
        types,
        local_overrides,
        borrow_deps,
        reads: &mut eff.reads,
        read_locals: &mut read_locals,
        dup_places: &mut eff.dup_places,
    };
    match stmt {
        MirStmt::Assign(place, rvalue) => {
            collect_rvalue_reads(rvalue, &mut ctx);
            eff.is_ctor = matches!(rvalue, Rvalue::Struct { .. } | Rvalue::Enum { .. });
            if place.projections.is_empty() {
                if rc_locals.contains(&place.local) {
                    eff.def = Some(place.local);
                    let place_ty = effective_fn_local_ty(func, place.local, local_overrides);
                    if types.rc_kind(place_ty) != RcKind::Copy {
                        eff.extracts_into_rc_dst = matches!(rvalue, Rvalue::ExtractField { .. });
                    }
                }
            } else {
                collect_projected_def(
                    place,
                    &mut eff.def_proj,
                    &mut eff.def_proj_reads_base,
                    &mut ctx,
                );
            }
        }
        MirStmt::WriteStatic { value, .. } => {
            collect_operand_reads(value, true, &mut ctx);
        }
        MirStmt::PushCap {
            value, inout_place, ..
        } => {
            if let Some(p) = inout_place {
                collect_place_borrow_reads(p, &mut ctx);
                collect_operand_reads(value, false, &mut ctx);
            } else {
                collect_operand_reads(value, true, &mut ctx);
            }
        }
        MirStmt::PopCap | MirStmt::Nop => {}
        MirStmt::ContractCheck { cond, .. } => {
            collect_operand_reads(cond, false, &mut ctx);
        }
        MirStmt::InvariantCheck { value, .. } => {
            collect_operand_reads(value, false, &mut ctx);
        }
        MirStmt::DiscardUnique { local, .. } => {
            if rc_locals.contains(local) {
                eff.reads.push(ReadAccess {
                    local: *local,
                    kind: ReadKind::Consume,
                });
            }
        }
    }
    extend_reads_with_borrow_deps(&read_locals, rc_locals, borrow_deps, &mut eff.reads);
    eff
}

fn place_mentions_local(place: &Place, target: LocalId) -> bool {
    if place.local == target {
        return true;
    }
    place.projections.iter().any(|proj| match proj {
        Projection::Index(op) => operand_mentions_local(op, target),
        _ => false,
    })
}

fn operand_mentions_local(op: &Operand, target: LocalId) -> bool {
    match op {
        Operand::Copy(p) | Operand::Move(p) => place_mentions_local(p, target),
        Operand::Const(_) => false,
    }
}

fn rvalue_mentions_local(rv: &Rvalue, target: LocalId) -> bool {
    match rv {
        Rvalue::Use(op)
        | Rvalue::Unary(_, op)
        | Rvalue::Len(op)
        | Rvalue::Discriminant(op)
        | Rvalue::ExtractField { base: op, .. }
        | Rvalue::MatchTest { scrutinee: op, .. }
        | Rvalue::WrapResult { value: op, .. } => operand_mentions_local(op, target),
        Rvalue::WrapOption(Some(op)) => operand_mentions_local(op, target),
        Rvalue::WrapOption(None)
        | Rvalue::ReadStatic(_)
        | Rvalue::ReadConst(_)
        | Rvalue::ReadOld(_) => false,
        Rvalue::Binary(_, a, b) | Rvalue::ArrayRepeat { elem: a, count: b } => {
            operand_mentions_local(a, target) || operand_mentions_local(b, target)
        }
        Rvalue::Tuple(ops) | Rvalue::Array(ops) | Rvalue::Enum { fields: ops, .. } => {
            ops.iter().any(|op| operand_mentions_local(op, target))
        }
        Rvalue::Struct { fields, .. } => fields
            .iter()
            .any(|(_, op)| operand_mentions_local(op, target)),
        Rvalue::PlaceRef { place, .. } => place_mentions_local(place, target),
        Rvalue::Closure { captures, .. } => captures
            .iter()
            .any(|(_, op)| operand_mentions_local(op, target)),
    }
}

fn fn_mentions_local(func: &MirFn, target: LocalId) -> bool {
    for bb in &func.blocks {
        for stmt in &bb.stmts {
            let hit = match stmt {
                MirStmt::Assign(p, rv) => {
                    place_mentions_local(p, target) || rvalue_mentions_local(rv, target)
                }
                MirStmt::WriteStatic { value, .. } => operand_mentions_local(value, target),
                MirStmt::PushCap {
                    value, inout_place, ..
                } => {
                    operand_mentions_local(value, target)
                        || inout_place
                            .as_ref()
                            .is_some_and(|p| place_mentions_local(p, target))
                }
                MirStmt::ContractCheck { cond, .. } => operand_mentions_local(cond, target),
                MirStmt::InvariantCheck { value, .. } => operand_mentions_local(value, target),
                MirStmt::DiscardUnique { local, .. } => *local == target,
                MirStmt::PopCap | MirStmt::Nop => false,
            };
            if hit {
                return true;
            }
        }
        let term_hit = match &bb.terminator {
            Terminator::Return(op) | Terminator::Fail(op) | Terminator::Branch { cond: op, .. } => {
                operand_mentions_local(op, target)
            }
            Terminator::Call {
                callee, args, dst, ..
            } => {
                let callee_hit = match callee {
                    MirCallee::Indirect(op) => operand_mentions_local(op, target),
                    _ => false,
                };
                callee_hit
                    || place_mentions_local(dst, target)
                    || args.iter().any(|a| {
                        operand_mentions_local(&a.operand, target)
                            || a.inout_place
                                .as_ref()
                                .is_some_and(|p| place_mentions_local(p, target))
                    })
            }
            Terminator::Goto(_) | Terminator::Trap { .. } | Terminator::Unreachable => false,
        };
        if term_hit {
            return true;
        }
    }
    false
}

fn collect_postcond_used_take_params(
    program: &MirProgram,
    func: &MirFn,
    clauses: &[MirContractClause],
    take_params: &BTreeSet<LocalId>,
) -> Vec<LocalId> {
    if clauses.is_empty() || take_params.is_empty() {
        return Vec::new();
    }
    let mut used = Vec::new();
    for (idx, param) in func.params.iter().enumerate() {
        if !take_params.contains(&param.local) {
            continue;
        }
        let is_used = clauses.iter().any(|clause| {
            program.get_fn(clause.eval_fn).is_some_and(|eval_fn| {
                eval_fn
                    .params
                    .get(idx)
                    .is_some_and(|ep| fn_mentions_local(eval_fn, ep.local))
            })
        });
        if is_used {
            used.push(param.local);
        }
    }
    used
}

#[allow(clippy::too_many_arguments)]
fn collect_term_effects(
    program: &MirProgram,
    func: &MirFn,
    term: &Terminator,
    rc_locals: &BTreeSet<LocalId>,
    types: &CTypeRegistry,
    local_overrides: &BTreeMap<LocalId, Ty>,
    fn_err_tys: &BTreeMap<MirFnId, Ty>,
    borrow_deps: &BTreeMap<LocalId, BTreeSet<LocalId>>,
    ensure_take_borrows: &[LocalId],
    onfail_take_borrows: &[LocalId],
) -> Effects {
    let mut eff = Effects::default();
    let mut read_locals = BTreeSet::new();
    match term {
        Terminator::Goto(_) | Terminator::Trap { .. } | Terminator::Unreachable => {}
        Terminator::Branch { cond, .. } => {
            let mut ctx = CollectCtx {
                program,
                func,
                rc_locals,
                types,
                local_overrides,
                borrow_deps,
                reads: &mut eff.reads,
                read_locals: &mut read_locals,
                dup_places: &mut eff.dup_places,
            };
            collect_operand_reads(cond, false, &mut ctx);
        }
        Terminator::Return(op) => {
            let mut ctx = CollectCtx {
                program,
                func,
                rc_locals,
                types,
                local_overrides,
                borrow_deps,
                reads: &mut eff.reads,
                read_locals: &mut read_locals,
                dup_places: &mut eff.dup_places,
            };
            collect_operand_reads(op, true, &mut ctx);
            for &local in ensure_take_borrows {
                if rc_locals.contains(&local) {
                    eff.reads.push(ReadAccess {
                        local,
                        kind: ReadKind::Borrow,
                    });
                    read_locals.insert(local);
                }
            }
        }
        Terminator::Fail(op) => {
            let mut ctx = CollectCtx {
                program,
                func,
                rc_locals,
                types,
                local_overrides,
                borrow_deps,
                reads: &mut eff.reads,
                read_locals: &mut read_locals,
                dup_places: &mut eff.dup_places,
            };
            collect_operand_reads(op, true, &mut ctx);
            for &local in onfail_take_borrows {
                if rc_locals.contains(&local) {
                    eff.reads.push(ReadAccess {
                        local,
                        kind: ReadKind::Borrow,
                    });
                    read_locals.insert(local);
                }
            }
        }
        Terminator::Call {
            callee,
            args,
            dst,
            unwind_fail_bb,
            ..
        } => {
            let arg_modes = resolve_call_arg_modes(
                program,
                func,
                callee,
                args.len(),
                local_overrides,
                fn_err_tys,
            );
            let mut ctx = CollectCtx {
                program,
                func,
                rc_locals,
                types,
                local_overrides,
                borrow_deps,
                reads: &mut eff.reads,
                read_locals: &mut read_locals,
                dup_places: &mut eff.dup_places,
            };
            if let MirCallee::Indirect(op) = callee {
                collect_operand_reads(op, false, &mut ctx);
            }
            for (idx, arg) in args.iter().enumerate() {
                if let Some(p) = &arg.inout_place {
                    collect_place_borrow_reads(p, &mut ctx);
                    collect_operand_reads(&arg.operand, false, &mut ctx);
                } else {
                    let consuming =
                        arg_modes.get(idx).copied().unwrap_or(ParamMode::Borrow) == ParamMode::Take;
                    collect_operand_reads(&arg.operand, consuming, &mut ctx);
                }
            }
            if dst.projections.is_empty() {
                if rc_locals.contains(&dst.local) {
                    eff.def = Some(dst.local);
                }
            } else {
                collect_projected_def(
                    dst,
                    &mut eff.def_proj,
                    &mut eff.def_proj_reads_base,
                    &mut ctx,
                );
            }
            if unwind_fail_bb.is_none()
                && func.is_fallible
                && !onfail_take_borrows.is_empty()
                && !resolve_place_ty(program, func, dst, Some(local_overrides), Some(fn_err_tys))
                    .is_some_and(|t| is_result_ty(&t))
            {
                let callee_is_fallible = match callee {
                    MirCallee::Fn(cid)
                    | MirCallee::Indirect(Operand::Const(MirConst::FnRef(cid))) => {
                        program.get_fn(*cid).is_some_and(|cf| cf.is_fallible)
                    }
                    MirCallee::Indirect(op) => {
                        matches!(
                            operand_ty(program, func, op, Some(local_overrides), Some(fn_err_tys)),
                            Some(Ty::Fn { ret, .. }) if !ret.errors.is_empty()
                        )
                    }
                    MirCallee::Builtin { target, method } => matches!(
                        (target.as_str(), method.as_str()),
                        ("Vec", "try_push") | ("Shared", "try_new")
                    ),
                    MirCallee::CapOp { cap_name, op_name } => {
                        let impl_fids = cap_op_impl_fns(program, cap_name, op_name);
                        if impl_fids.is_empty() {
                            builtin_cap_op_result_ty(cap_name, op_name).is_some()
                        } else {
                            impl_fids
                                .into_iter()
                                .any(|cid| program.get_fn(cid).is_some_and(|cf| cf.is_fallible))
                        }
                    }
                };
                if callee_is_fallible {
                    for &local in onfail_take_borrows {
                        if rc_locals.contains(&local) {
                            eff.reads.push(ReadAccess {
                                local,
                                kind: ReadKind::Borrow,
                            });
                            read_locals.insert(local);
                        }
                    }
                }
            }
        }
    }
    extend_reads_with_borrow_deps(&read_locals, rc_locals, borrow_deps, &mut eff.reads);
    eff
}

struct CollectCtx<'a> {
    program: &'a MirProgram,
    func: &'a MirFn,
    rc_locals: &'a BTreeSet<LocalId>,
    types: &'a CTypeRegistry,
    local_overrides: &'a BTreeMap<LocalId, Ty>,
    borrow_deps: &'a BTreeMap<LocalId, BTreeSet<LocalId>>,
    reads: &'a mut Vec<ReadAccess>,
    read_locals: &'a mut BTreeSet<LocalId>,
    dup_places: &'a mut Vec<Place>,
}

fn resolve_call_arg_modes(
    program: &MirProgram,
    func: &MirFn,
    callee: &MirCallee,
    arg_count: usize,
    local_overrides: &BTreeMap<LocalId, Ty>,
    fn_err_tys: &BTreeMap<MirFnId, Ty>,
) -> Vec<ParamMode> {
    match callee {
        MirCallee::Fn(fn_id) => {
            if let Some(callee_fn) = program.get_fn(*fn_id) {
                (0..arg_count)
                    .map(|i| {
                        callee_fn
                            .params
                            .get(i)
                            .map_or(ParamMode::Borrow, |p| p.mode)
                    })
                    .collect()
            } else {
                vec![ParamMode::Borrow; arg_count]
            }
        }
        MirCallee::Indirect(op) => {
            if let Some(Ty::Fn { params, .. }) =
                operand_ty(program, func, op, Some(local_overrides), Some(fn_err_tys))
            {
                (0..arg_count)
                    .map(|i| params.get(i).map_or(ParamMode::Borrow, |(mode, _)| *mode))
                    .collect()
            } else {
                vec![ParamMode::Borrow; arg_count]
            }
        }
        MirCallee::CapOp { cap_name, op_name } => {
            let impl_fn = program
                .cap_impls
                .iter()
                .find(|((c, _), _)| c == cap_name)
                .and_then(|(_, ops)| ops.get(op_name))
                .and_then(|fn_id| program.get_fn(*fn_id));
            if let Some(callee_fn) = impl_fn {
                let offset =
                    usize::from(callee_fn.params.first().is_some_and(|p| p.name == "self"));
                (0..arg_count)
                    .map(|i| {
                        callee_fn
                            .params
                            .get(i + offset)
                            .map_or(ParamMode::Borrow, |p| p.mode)
                    })
                    .collect()
            } else {
                vec![ParamMode::Borrow; arg_count]
            }
        }
        MirCallee::Builtin { target, method } => (0..arg_count)
            .map(|i| builtin_arg_mode(target.as_str(), method.as_str(), i))
            .collect(),
    }
}

fn builtin_arg_mode(target: &str, method: &str, arg_idx: usize) -> ParamMode {
    match (target, method, arg_idx) {
        ("StringBuilder", "finish", 0) => ParamMode::Take,
        ("StringBuilder", "push_str" | "push_byte", 0) => ParamMode::Inout,
        ("StringBuilder", "push_str", 1) => ParamMode::Borrow,
        ("Vec", "push" | "try_push", 1) => ParamMode::Take,
        ("Vec" | "MutSlice", "set", 2) => ParamMode::Take,
        ("Map", "insert", 1 | 2) => ParamMode::Take,
        ("Store", "insert", 1) => ParamMode::Take,
        ("Shared", "new" | "try_new" | "update", 0) => ParamMode::Take,
        ("TaskScope", "spawn" | "spawn_parallel", 1) => ParamMode::Take,
        ("task", "scope", 0) => ParamMode::Borrow,
        ("ui", "vstack" | "hstack" | "button" | "input" | "checkbox", 1) => ParamMode::Take,
        _ => ParamMode::Borrow,
    }
}

fn operand_ty(
    program: &MirProgram,
    func: &MirFn,
    op: &Operand,
    local_overrides: Option<&BTreeMap<LocalId, Ty>>,
    fn_err_tys: Option<&BTreeMap<MirFnId, Ty>>,
) -> Option<Ty> {
    match op {
        Operand::Copy(place) | Operand::Move(place) => {
            resolve_place_ty(program, func, place, local_overrides, fn_err_tys)
        }
        Operand::Const(c) => mir_const_ty(program, c, fn_err_tys),
    }
}

fn resolve_place_ty(
    program: &MirProgram,
    func: &MirFn,
    place: &Place,
    local_overrides: Option<&BTreeMap<LocalId, Ty>>,
    _fn_err_tys: Option<&BTreeMap<MirFnId, Ty>>,
) -> Option<Ty> {
    let mut ty = local_overrides
        .and_then(|m| m.get(&place.local).cloned())
        .or_else(|| func.locals.get(place.local.0).map(|l| l.ty.clone()))?;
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
                Ty::Named { name, .. } if name == "Bytes" || name == "String" || name == "str" => {
                    Ty::Prim(PrimTy::U8)
                }
                Ty::Prim(PrimTy::String | PrimTy::Str | PrimTy::StaticStr) => Ty::Prim(PrimTy::U8),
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

fn may_contain_rc_via_proj(
    program: &MirProgram,
    ty: &Ty,
    types: &CTypeRegistry,
    seen: &mut BTreeSet<String>,
) -> bool {
    if types.rc_kind(ty) != RcKind::Copy {
        return true;
    }
    match ty {
        Ty::Array(elem, _) | Ty::Range(elem) => may_contain_rc_via_proj(program, elem, types, seen),
        Ty::Tuple(elems) => elems
            .iter()
            .any(|e| may_contain_rc_via_proj(program, e, types, seen)),
        Ty::Named { name, args } => {
            if args
                .iter()
                .any(|a| may_contain_rc_via_proj(program, a, types, seen))
            {
                return true;
            }
            if !seen.insert(name.clone()) {
                return false;
            }
            if let Some(sdef) = program.structs.get(name) {
                return sdef
                    .fields
                    .iter()
                    .any(|(_, fty)| may_contain_rc_via_proj(program, fty, types, seen));
            }
            if let Some(payloads) = program.enum_payloads.get(name) {
                return payloads.values().any(|tys| {
                    tys.iter()
                        .any(|pty| may_contain_rc_via_proj(program, pty, types, seen))
                });
            }
            false
        }
        _ => false,
    }
}

fn collect_rvalue_reads(rv: &Rvalue, ctx: &mut CollectCtx<'_>) {
    match rv {
        Rvalue::Use(op) => collect_operand_reads(op, true, ctx),
        Rvalue::Unary(_, op) => collect_operand_reads(op, false, ctx),
        Rvalue::Binary(op, lhs, rhs) => {
            let consuming = matches!(op, BinaryOp::Range);
            collect_operand_reads(lhs, consuming, ctx);
            collect_operand_reads(rhs, consuming, ctx);
        }
        Rvalue::Tuple(ops) | Rvalue::Array(ops) => {
            for op in ops {
                collect_operand_reads(op, true, ctx);
            }
        }
        Rvalue::ArrayRepeat { elem, count } => {
            collect_operand_reads(elem, true, ctx);
            collect_operand_reads(count, false, ctx);
        }
        Rvalue::Struct { fields, .. } => {
            for (_, op) in fields {
                collect_operand_reads(op, true, ctx);
            }
        }
        Rvalue::Enum { fields, .. } => {
            for op in fields {
                collect_operand_reads(op, true, ctx);
            }
        }
        Rvalue::WrapOption(Some(op)) | Rvalue::WrapResult { value: op, .. } => {
            collect_operand_reads(op, true, ctx);
        }
        Rvalue::Closure { captures, .. } => {
            for (_, op) in captures {
                collect_operand_reads(op, true, ctx);
            }
        }
        Rvalue::PlaceRef { place, .. } => collect_place_borrow_reads(place, ctx),
        Rvalue::Len(op)
        | Rvalue::Discriminant(op)
        | Rvalue::ExtractField { base: op, .. }
        | Rvalue::MatchTest { scrutinee: op, .. } => {
            collect_operand_reads(op, false, ctx);
        }
        Rvalue::WrapOption(None)
        | Rvalue::ReadStatic(_)
        | Rvalue::ReadConst(_)
        | Rvalue::ReadOld(_) => {}
    }
}

fn collect_operand_reads(op: &Operand, consuming: bool, ctx: &mut CollectCtx<'_>) {
    match op {
        Operand::Copy(place) | Operand::Move(place) => {
            collect_place_index_reads(place, ctx);
            ctx.read_locals.insert(place.local);
            if ctx.rc_locals.contains(&place.local) {
                let kind = if place.projections.is_empty() && consuming {
                    ReadKind::Consume
                } else {
                    ReadKind::Borrow
                };
                ctx.reads.push(ReadAccess {
                    local: place.local,
                    kind,
                });
            }
            if consuming && !place.projections.is_empty() {
                if let Some(proj_ty) = resolve_place_ty(
                    ctx.program,
                    ctx.func,
                    place,
                    Some(ctx.local_overrides),
                    None,
                ) {
                    if ctx.types.rc_kind(&proj_ty) != RcKind::Copy {
                        ctx.dup_places.push(place.clone());
                    }
                }
            }
        }
        Operand::Const(_) => {}
    }
}

fn collect_place_index_reads(place: &Place, ctx: &mut CollectCtx<'_>) {
    for proj in &place.projections {
        if let Projection::Index(idx_op) = proj {
            collect_operand_reads(idx_op, false, ctx);
        }
    }
}

fn collect_place_borrow_reads(place: &Place, ctx: &mut CollectCtx<'_>) {
    collect_place_index_reads(place, ctx);
    ctx.read_locals.insert(place.local);
    if ctx.rc_locals.contains(&place.local) {
        ctx.reads.push(ReadAccess {
            local: place.local,
            kind: ReadKind::Borrow,
        });
    }
}

fn collect_projected_def(
    place: &Place,
    def_proj: &mut Option<Place>,
    def_proj_reads_base: &mut bool,
    ctx: &mut CollectCtx<'_>,
) {
    collect_place_index_reads(place, ctx);
    if resolve_place_ty(
        ctx.program,
        ctx.func,
        place,
        Some(ctx.local_overrides),
        None,
    )
    .is_some_and(|ty| ctx.types.rc_kind(&ty) != RcKind::Copy)
    {
        *def_proj = Some(place.clone());
        *def_proj_reads_base = ctx.read_locals.contains(&place.local)
            || ctx.read_locals.iter().any(|l| {
                ctx.borrow_deps
                    .get(l)
                    .is_some_and(|owners| owners.contains(&place.local))
            });
    }
    if !ctx.rc_locals.contains(&place.local) {
        ctx.read_locals.insert(place.local);
    }
    if ctx.rc_locals.contains(&place.local) {
        ctx.reads.push(ReadAccess {
            local: place.local,
            kind: ReadKind::Borrow,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use faro_diag::Span;
    use faro_mir::{MirArg, MirConst, MirParam, MirProgram, MirStructDef};
    use faro_types::ty::PrimTy;
    use faro_types::ty::Ty;

    fn dummy_span() -> Span {
        Span::new("test.faro", 0, 0)
    }

    fn make_take_fn(prog: &mut MirProgram, name: &str) -> MirFnId {
        let mut f = MirFn::new(name, "m", Ty::Prim(PrimTy::Unit), dummy_span());
        let p = f.alloc_local(Some("x".into()), Ty::Prim(PrimTy::String), false, false);
        f.params.push(MirParam {
            local: p,
            name: "x".into(),
            mode: ParamMode::Take,
            ty: Ty::Prim(PrimTy::String),
        });
        f.set_terminator(
            BlockId(0),
            Terminator::Return(Operand::Const(MirConst::Unit)),
        );
        prog.alloc_fn(f)
    }

    fn make_borrow_fn(prog: &mut MirProgram, name: &str) -> MirFnId {
        let mut f = MirFn::new(name, "m", Ty::Prim(PrimTy::Unit), dummy_span());
        let p = f.alloc_local(Some("x".into()), Ty::Prim(PrimTy::String), false, false);
        f.params.push(MirParam {
            local: p,
            name: "x".into(),
            mode: ParamMode::Borrow,
            ty: Ty::Prim(PrimTy::String),
        });
        f.set_terminator(
            BlockId(0),
            Terminator::Return(Operand::Const(MirConst::Unit)),
        );
        prog.alloc_fn(f)
    }

    #[test]
    fn copy_only_function_has_zero_rc_ops_fast_path() {
        let mut f = MirFn::new("add_one", "m", Ty::Prim(PrimTy::I64), dummy_span());
        let p0 = f.alloc_local(Some("x".into()), Ty::Prim(PrimTy::I64), false, false);
        f.params.push(MirParam {
            local: p0,
            name: "x".into(),
            mode: ParamMode::Borrow,
            ty: Ty::Prim(PrimTy::I64),
        });
        let ret = f.alloc_local(None, Ty::Prim(PrimTy::I64), true, false);
        f.push_stmt(
            BlockId(0),
            MirStmt::Assign(
                Place::local(ret),
                Rvalue::Binary(
                    BinaryOp::Add,
                    Operand::Copy(Place::local(p0)),
                    Operand::Const(MirConst::Int(1, Ty::Prim(PrimTy::I64))),
                ),
            ),
        );
        f.set_terminator(
            BlockId(0),
            Terminator::Return(Operand::Move(Place::local(ret))),
        );

        let prog = MirProgram::new();
        let types = CTypeRegistry::new();
        let plan = analyze_fn_rc(&prog, &f, &types);
        assert!(plan.managed_locals.is_empty());
        assert!(plan.blocks.is_empty());
        assert_eq!(plan.total_rc_ops, 0);
    }

    #[test]
    fn single_use_owned_string_return_has_zero_dups_and_zero_drops() {
        let mut f = MirFn::new("make_str", "m", Ty::Prim(PrimTy::String), dummy_span());
        let s = f.alloc_local(Some("s".into()), Ty::Prim(PrimTy::String), false, false);
        f.push_stmt(
            BlockId(0),
            MirStmt::Assign(
                Place::local(s),
                Rvalue::Use(Operand::Const(MirConst::Str("hello".into()))),
            ),
        );
        f.set_terminator(
            BlockId(0),
            Terminator::Return(Operand::Copy(Place::local(s))),
        );

        let prog = MirProgram::new();
        let types = CTypeRegistry::new();
        let plan = analyze_fn_rc(&prog, &f, &types);
        assert_eq!(plan.managed_locals, BTreeSet::from([s]));
        assert_eq!(plan.total_rc_ops, 0);
        let bb0 = &plan.blocks[&BlockId(0)];
        assert!(bb0.before_stmt.is_empty());
        assert!(bb0.after_stmt.is_empty());
        assert!(bb0.before_term.is_empty());
        assert!(bb0.edge_drops.is_empty());
    }

    #[test]
    fn multi_use_string_in_tuple_and_two_take_calls_dups_first_and_moves_last() {
        let mut prog = MirProgram::new();
        let take_fn = make_take_fn(&mut prog, "consume_str");

        let tuple_ty = Ty::Tuple(vec![Ty::Prim(PrimTy::String), Ty::Prim(PrimTy::String)]);
        let mut f = MirFn::new("dup_pair", "m", tuple_ty.clone(), dummy_span());
        let s = f.alloc_local(Some("s".into()), Ty::Prim(PrimTy::String), false, false);
        let pair = f.alloc_local(None, tuple_ty, false, false);
        f.push_stmt(
            BlockId(0),
            MirStmt::Assign(
                Place::local(s),
                Rvalue::Use(Operand::Const(MirConst::Str("hi".into()))),
            ),
        );
        f.push_stmt(
            BlockId(0),
            MirStmt::Assign(
                Place::local(pair),
                Rvalue::Tuple(vec![
                    Operand::Copy(Place::local(s)),
                    Operand::Copy(Place::local(s)),
                ]),
            ),
        );
        f.set_terminator(
            BlockId(0),
            Terminator::Return(Operand::Move(Place::local(pair))),
        );

        let mut types = CTypeRegistry::new();
        types.c_type(&Ty::Tuple(vec![
            Ty::Prim(PrimTy::String),
            Ty::Prim(PrimTy::String),
        ]));
        let plan = analyze_fn_rc(&prog, &f, &types);
        assert_eq!(plan.total_rc_ops, 1);
        let bb0 = &plan.blocks[&BlockId(0)];
        assert_eq!(bb0.before_stmt.get(&1), Some(&vec![RcOp::Dup(s)]));
        assert!(bb0.after_stmt.is_empty());
        assert!(bb0.before_term.is_empty());

        // Two sequential `take` calls consuming the same String `x`.
        let mut g = MirFn::new("two_calls", "m", Ty::Prim(PrimTy::Unit), dummy_span());
        let x = g.alloc_local(Some("x".into()), Ty::Prim(PrimTy::String), false, false);
        let d1 = g.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
        let d2 = g.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
        let bb1 = g.alloc_block();
        let bb2 = g.alloc_block();

        g.push_stmt(
            BlockId(0),
            MirStmt::Assign(
                Place::local(x),
                Rvalue::Use(Operand::Const(MirConst::Str("abc".into()))),
            ),
        );
        g.set_terminator(
            BlockId(0),
            Terminator::Call {
                callee: MirCallee::Fn(take_fn),
                args: vec![MirArg {
                    operand: Operand::Copy(Place::local(x)),
                    inout_place: None,
                }],
                dst: Place::local(d1),
                next_bb: bb1,
                unwind_fail_bb: None,
                span: dummy_span(),
            },
        );
        g.set_terminator(
            bb1,
            Terminator::Call {
                callee: MirCallee::Fn(take_fn),
                args: vec![MirArg {
                    operand: Operand::Copy(Place::local(x)),
                    inout_place: None,
                }],
                dst: Place::local(d2),
                next_bb: bb2,
                unwind_fail_bb: None,
                span: dummy_span(),
            },
        );
        g.set_terminator(bb2, Terminator::Return(Operand::Const(MirConst::Unit)));

        let plan_g = analyze_fn_rc(&prog, &g, &types);
        assert_eq!(plan_g.total_rc_ops, 1);
        assert_eq!(plan_g.blocks[&BlockId(0)].before_term, vec![RcOp::Dup(x)]);
        assert!(plan_g.blocks[&bb1].before_term.is_empty());
    }

    #[test]
    fn borrow_call_argument_does_not_dup_and_caller_drops_when_dead() {
        let mut prog = MirProgram::new();
        let borrow_fn = make_borrow_fn(&mut prog, "inspect_str");

        let mut f = MirFn::new("borrow_then_die", "m", Ty::Prim(PrimTy::Unit), dummy_span());
        let s = f.alloc_local(Some("s".into()), Ty::Prim(PrimTy::String), false, false);
        let d1 = f.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
        let d2 = f.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
        let bb1 = f.alloc_block();
        let bb2 = f.alloc_block();

        f.push_stmt(
            BlockId(0),
            MirStmt::Assign(
                Place::local(s),
                Rvalue::Use(Operand::Const(MirConst::Str("abc".into()))),
            ),
        );
        // First borrow call: `s` is reused in `bb1`, so 0 Dups and 0 Drops here.
        f.set_terminator(
            BlockId(0),
            Terminator::Call {
                callee: MirCallee::Fn(borrow_fn),
                args: vec![MirArg {
                    operand: Operand::Copy(Place::local(s)),
                    inout_place: None,
                }],
                dst: Place::local(d1),
                next_bb: bb1,
                unwind_fail_bb: None,
                span: dummy_span(),
            },
        );
        // Second borrow call: `s` is dead after `bb1`, so caller drops `s` on `edge_drops[bb2]`.
        f.set_terminator(
            bb1,
            Terminator::Call {
                callee: MirCallee::Fn(borrow_fn),
                args: vec![MirArg {
                    operand: Operand::Copy(Place::local(s)),
                    inout_place: None,
                }],
                dst: Place::local(d2),
                next_bb: bb2,
                unwind_fail_bb: None,
                span: dummy_span(),
            },
        );
        f.set_terminator(bb2, Terminator::Return(Operand::Const(MirConst::Unit)));

        let types = CTypeRegistry::new();
        let plan = analyze_fn_rc(&prog, &f, &types);
        assert!(plan.blocks[&BlockId(0)].before_term.is_empty());
        assert!(plan.blocks[&BlockId(0)].edge_drops.is_empty());
        assert!(plan.blocks[&bb1].before_term.is_empty());
        assert_eq!(plan.blocks[&bb1].edge_drops.get(&bb2), Some(&vec![s]));
        assert_eq!(plan.total_rc_ops, 1);
    }

    #[test]
    fn borrow_param_duped_when_copied_or_returned_and_never_dropped() {
        let mut prog = MirProgram::new();
        let mut f = MirFn::new("clone_param", "m", Ty::Prim(PrimTy::String), dummy_span());
        let b = f.alloc_local(Some("b".into()), Ty::Prim(PrimTy::String), false, false);
        f.params.push(MirParam {
            local: b,
            name: "b".into(),
            mode: ParamMode::Borrow,
            ty: Ty::Prim(PrimTy::String),
        });
        let copy_local = f.alloc_local(Some("y".into()), Ty::Prim(PrimTy::String), false, false);
        f.push_stmt(
            BlockId(0),
            MirStmt::Assign(
                Place::local(copy_local),
                Rvalue::Use(Operand::Copy(Place::local(b))),
            ),
        );
        f.set_terminator(
            BlockId(0),
            Terminator::Return(Operand::Move(Place::local(copy_local))),
        );
        let fid = prog.alloc_fn(f);

        // Also test direct `return b` of a borrow param.
        let mut g = MirFn::new("ret_borrow", "m", Ty::Prim(PrimTy::String), dummy_span());
        let gb = g.alloc_local(Some("b".into()), Ty::Prim(PrimTy::String), false, false);
        g.params.push(MirParam {
            local: gb,
            name: "b".into(),
            mode: ParamMode::Borrow,
            ty: Ty::Prim(PrimTy::String),
        });
        g.set_terminator(
            BlockId(0),
            Terminator::Return(Operand::Copy(Place::local(gb))),
        );
        let gid = prog.alloc_fn(g);

        let types = CTypeRegistry::new();
        let plans = analyze_program_rc(&prog, &types);

        let pf = &plans[&fid];
        assert!(!pf.managed_locals.contains(&b));
        assert_eq!(pf.total_rc_ops, 1);
        assert_eq!(
            pf.blocks[&BlockId(0)].before_stmt.get(&0),
            Some(&vec![RcOp::Dup(b)])
        );

        let pg = &plans[&gid];
        assert!(!pg.managed_locals.contains(&gb));
        assert_eq!(pg.total_rc_ops, 1);
        assert_eq!(pg.blocks[&BlockId(0)].before_term, vec![RcOp::Dup(gb)]);
    }

    #[test]
    fn inout_param_drops_old_on_overwrite_dups_on_copy_out_and_never_drops_on_exit() {
        let mut f = MirFn::new("inout_ops", "m", Ty::Prim(PrimTy::String), dummy_span());
        let io = f.alloc_local(Some("io".into()), Ty::Prim(PrimTy::String), true, false);
        f.params.push(MirParam {
            local: io,
            name: "io".into(),
            mode: ParamMode::Inout,
            ty: Ty::Prim(PrimTy::String),
        });
        let out = f.alloc_local(Some("out".into()), Ty::Prim(PrimTy::String), false, false);
        f.push_stmt(
            BlockId(0),
            MirStmt::Assign(
                Place::local(out),
                Rvalue::Use(Operand::Copy(Place::local(io))),
            ),
        );
        f.push_stmt(
            BlockId(0),
            MirStmt::Assign(
                Place::local(io),
                Rvalue::Use(Operand::Const(MirConst::Str("updated".into()))),
            ),
        );
        f.set_terminator(
            BlockId(0),
            Terminator::Return(Operand::Move(Place::local(out))),
        );

        let prog = MirProgram::new();
        let types = CTypeRegistry::new();
        let plan = analyze_fn_rc(&prog, &f, &types);
        assert!(!plan.managed_locals.contains(&io));
        assert_eq!(plan.total_rc_ops, 2);
        let bb0 = &plan.blocks[&BlockId(0)];
        assert_eq!(bb0.before_stmt.get(&0), Some(&vec![RcOp::Dup(io)]));
        assert_eq!(bb0.before_stmt.get(&1), Some(&vec![RcOp::Drop(io)]));
        assert!(bb0.after_stmt.is_empty());
        assert!(bb0.before_term.is_empty());
        assert!(bb0.edge_drops.is_empty());
    }

    #[test]
    fn extract_field_and_projected_place_dup_dst_before_dropping_dead_base() {
        let mut prog = MirProgram::new();
        prog.structs.insert(
            "Packet".into(),
            MirStructDef {
                name: "Packet".into(),
                module_id: "m".into(),
                is_pub: true,
                fields: vec![("label".into(), Ty::Prim(PrimTy::String))],
                is_unique: false,
                is_repr_c: false,
                is_packed: false,
                align: None,
                invariants: vec![],
                discard_fn: None,
            },
        );
        let packet_ty = Ty::Named {
            name: "Packet".into(),
            args: vec![],
        };
        let tuple_ty = Ty::Tuple(vec![Ty::Prim(PrimTy::String), Ty::Prim(PrimTy::I64)]);

        let mut f = MirFn::new("proj_read", "m", Ty::Prim(PrimTy::String), dummy_span());
        let p = f.alloc_local(Some("p".into()), packet_ty.clone(), false, false);
        f.params.push(MirParam {
            local: p,
            name: "p".into(),
            mode: ParamMode::Take,
            ty: packet_ty,
        });
        let s = f.alloc_local(Some("s".into()), Ty::Prim(PrimTy::String), false, false);
        f.push_stmt(
            BlockId(0),
            MirStmt::Assign(
                Place::local(s),
                Rvalue::Use(Operand::Copy(
                    Place::local(p).with_projection(Projection::Field("label".into())),
                )),
            ),
        );
        f.set_terminator(
            BlockId(0),
            Terminator::Return(Operand::Move(Place::local(s))),
        );
        let fid = prog.alloc_fn(f);

        let mut g = MirFn::new("extract_read", "m", Ty::Prim(PrimTy::String), dummy_span());
        let t = g.alloc_local(Some("t".into()), tuple_ty.clone(), false, false);
        g.params.push(MirParam {
            local: t,
            name: "t".into(),
            mode: ParamMode::Take,
            ty: tuple_ty,
        });
        let s2 = g.alloc_local(Some("s2".into()), Ty::Prim(PrimTy::String), false, false);
        g.push_stmt(
            BlockId(0),
            MirStmt::Assign(
                Place::local(s2),
                Rvalue::ExtractField {
                    base: Operand::Copy(Place::local(t)),
                    index: 0,
                },
            ),
        );
        g.set_terminator(
            BlockId(0),
            Terminator::Return(Operand::Move(Place::local(s2))),
        );
        let gid = prog.alloc_fn(g);

        let types = CTypeRegistry::from_program(&prog).expect("types");
        let plans = analyze_program_rc(&prog, &types);

        let pf = &plans[&fid];
        let p_label = Place::local(p).with_projection(Projection::Field("label".into()));
        assert_eq!(
            pf.blocks[&BlockId(0)].before_stmt.get(&0),
            Some(&vec![RcOp::DupPlace(p_label)])
        );
        assert_eq!(
            pf.blocks[&BlockId(0)].after_stmt.get(&0),
            Some(&vec![RcOp::Drop(p)])
        );

        let pg = &plans[&gid];
        assert_eq!(
            pg.blocks[&BlockId(0)].after_stmt.get(&0),
            Some(&vec![RcOp::Dup(s2), RcOp::Drop(t)])
        );
    }

    #[test]
    fn branch_drops_string_on_else_edge_when_used_only_in_then() {
        let mut f = MirFn::new("branch_drop", "m", Ty::Prim(PrimTy::String), dummy_span());
        let cond = f.alloc_local(Some("cond".into()), Ty::Prim(PrimTy::Bool), false, false);
        f.params.push(MirParam {
            local: cond,
            name: "cond".into(),
            mode: ParamMode::Borrow,
            ty: Ty::Prim(PrimTy::Bool),
        });
        let s = f.alloc_local(Some("s".into()), Ty::Prim(PrimTy::String), false, false);
        let then_bb = f.alloc_block();
        let else_bb = f.alloc_block();

        f.push_stmt(
            BlockId(0),
            MirStmt::Assign(
                Place::local(s),
                Rvalue::Use(Operand::Const(MirConst::Str("owned".into()))),
            ),
        );
        f.set_terminator(
            BlockId(0),
            Terminator::Branch {
                cond: Operand::Copy(Place::local(cond)),
                then_bb,
                else_bb,
            },
        );
        f.set_terminator(then_bb, Terminator::Return(Operand::Copy(Place::local(s))));
        f.set_terminator(
            else_bb,
            Terminator::Return(Operand::Const(MirConst::Str("fallback".into()))),
        );

        let prog = MirProgram::new();
        let types = CTypeRegistry::new();
        let plan = analyze_fn_rc(&prog, &f, &types);
        assert_eq!(plan.total_rc_ops, 1);
        let bb0 = &plan.blocks[&BlockId(0)];
        assert_eq!(bb0.edge_drops.get(&else_bb), Some(&vec![s]));
        assert!(!bb0.edge_drops.contains_key(&then_bb));
        assert!(plan.blocks[&then_bb].before_term.is_empty());
    }

    #[test]
    fn take_param_dropped_when_unused_while_borrow_and_inout_excluded() {
        let mut f = MirFn::new("param_modes", "m", Ty::Prim(PrimTy::I64), dummy_span());
        let p_take = f.alloc_local(Some("t".into()), Ty::Prim(PrimTy::String), false, false);
        let p_borrow = f.alloc_local(Some("b".into()), Ty::Prim(PrimTy::String), false, false);
        let p_inout = f.alloc_local(Some("io".into()), Ty::Prim(PrimTy::String), true, false);
        f.params.push(MirParam {
            local: p_take,
            name: "t".into(),
            mode: ParamMode::Take,
            ty: Ty::Prim(PrimTy::String),
        });
        f.params.push(MirParam {
            local: p_borrow,
            name: "b".into(),
            mode: ParamMode::Borrow,
            ty: Ty::Prim(PrimTy::String),
        });
        f.params.push(MirParam {
            local: p_inout,
            name: "io".into(),
            mode: ParamMode::Inout,
            ty: Ty::Prim(PrimTy::String),
        });
        f.set_terminator(
            BlockId(0),
            Terminator::Return(Operand::Const(MirConst::Int(7, Ty::Prim(PrimTy::I64)))),
        );

        let prog = MirProgram::new();
        let types = CTypeRegistry::new();
        let plan = analyze_fn_rc(&prog, &f, &types);
        assert_eq!(plan.managed_locals, BTreeSet::from([p_take]));
        assert!(!plan.managed_locals.contains(&p_borrow));
        assert!(!plan.managed_locals.contains(&p_inout));
        assert_eq!(plan.total_rc_ops, 1);
        assert_eq!(
            plan.blocks[&BlockId(0)].before_term,
            vec![RcOp::Drop(p_take)]
        );
    }

    #[test]
    fn reassigning_live_string_drops_old_value_before_overwrite() {
        let mut f = MirFn::new("reassign", "m", Ty::Prim(PrimTy::String), dummy_span());
        let s = f.alloc_local(Some("s".into()), Ty::Prim(PrimTy::String), true, false);
        let n = f.alloc_local(None, Ty::Prim(PrimTy::Usize), false, false);

        f.push_stmt(
            BlockId(0),
            MirStmt::Assign(
                Place::local(s),
                Rvalue::Use(Operand::Const(MirConst::Str("first".into()))),
            ),
        );
        f.push_stmt(
            BlockId(0),
            MirStmt::Assign(Place::local(n), Rvalue::Len(Operand::Copy(Place::local(s)))),
        );
        f.push_stmt(
            BlockId(0),
            MirStmt::Assign(
                Place::local(s),
                Rvalue::Use(Operand::Const(MirConst::Str("second".into()))),
            ),
        );
        f.set_terminator(
            BlockId(0),
            Terminator::Return(Operand::Copy(Place::local(s))),
        );

        let prog = MirProgram::new();
        let types = CTypeRegistry::new();
        let plan = analyze_fn_rc(&prog, &f, &types);
        assert_eq!(plan.total_rc_ops, 1);
        let bb0 = &plan.blocks[&BlockId(0)];
        assert_eq!(bb0.after_stmt.get(&1), Some(&vec![RcOp::Drop(s)]));

        let mut g = MirFn::new("reassign_take", "m", Ty::Prim(PrimTy::String), dummy_span());
        let p = g.alloc_local(Some("p".into()), Ty::Prim(PrimTy::String), true, false);
        g.params.push(MirParam {
            local: p,
            name: "p".into(),
            mode: ParamMode::Take,
            ty: Ty::Prim(PrimTy::String),
        });
        g.push_stmt(
            BlockId(0),
            MirStmt::Assign(
                Place::local(p),
                Rvalue::Use(Operand::Const(MirConst::Str("overwritten".into()))),
            ),
        );
        g.set_terminator(
            BlockId(0),
            Terminator::Return(Operand::Copy(Place::local(p))),
        );

        let plan_g = analyze_fn_rc(&prog, &g, &types);
        assert_eq!(plan_g.total_rc_ops, 1);
        assert_eq!(
            plan_g.blocks[&BlockId(0)].before_stmt.get(&0),
            Some(&vec![RcOp::Drop(p)])
        );
    }

    #[test]
    fn fbip_reset_reuse_detected_on_struct_overwrite_and_not_on_consumed_field() {
        let mut prog = MirProgram::new();
        prog.structs.insert(
            "Boxed".into(),
            MirStructDef {
                name: "Boxed".into(),
                module_id: "m".into(),
                is_pub: true,
                fields: vec![("label".into(), Ty::Prim(PrimTy::String))],
                is_unique: false,
                is_repr_c: false,
                is_packed: false,
                align: None,
                invariants: vec![],
                discard_fn: None,
            },
        );
        let boxed_ty = Ty::Named {
            name: "Boxed".into(),
            args: vec![],
        };

        // Sound overwrite reuse: `p = Boxed { label: "new" }` where `p` is not read in RHS.
        let mut f = MirFn::new("reuse_overwrite", "m", boxed_ty.clone(), dummy_span());
        let p = f.alloc_local(Some("p".into()), boxed_ty.clone(), true, false);
        f.params.push(MirParam {
            local: p,
            name: "p".into(),
            mode: ParamMode::Take,
            ty: boxed_ty.clone(),
        });
        f.push_stmt(
            BlockId(0),
            MirStmt::Assign(
                Place::local(p),
                Rvalue::Struct {
                    type_name: "Boxed".into(),
                    fields: vec![("label".into(), Operand::Const(MirConst::Str("new".into())))],
                },
            ),
        );
        f.set_terminator(
            BlockId(0),
            Terminator::Return(Operand::Move(Place::local(p))),
        );
        let f_id = prog.alloc_fn(f);

        // Constructing a new `q` that consumes `src` as a field operand must NOT emit `ResetReuse`
        // (doing so would clobber `src` before moving it into `q`).
        let mut g = MirFn::new("no_clobber_field", "m", boxed_ty.clone(), dummy_span());
        let src = g.alloc_local(Some("src".into()), boxed_ty.clone(), false, false);
        g.params.push(MirParam {
            local: src,
            name: "src".into(),
            mode: ParamMode::Take,
            ty: boxed_ty.clone(),
        });
        let q = g.alloc_local(Some("q".into()), boxed_ty, false, false);
        g.push_stmt(
            BlockId(0),
            MirStmt::Assign(
                Place::local(q),
                Rvalue::Struct {
                    type_name: "Boxed".into(),
                    fields: vec![("label".into(), Operand::Move(Place::local(src)))],
                },
            ),
        );
        g.set_terminator(
            BlockId(0),
            Terminator::Return(Operand::Move(Place::local(q))),
        );
        let g_id = prog.alloc_fn(g);

        let types = CTypeRegistry::from_program(&prog).expect("types");
        let plans = analyze_program_rc(&prog, &types);

        assert_eq!(plans[&f_id].total_rc_ops, 1);
        assert_eq!(
            plans[&f_id].blocks[&BlockId(0)].before_stmt.get(&0),
            Some(&vec![RcOp::ResetReuse { src: p, dst: p }])
        );

        assert_eq!(plans[&g_id].total_rc_ops, 0);
        assert!(plans[&g_id].blocks[&BlockId(0)].before_stmt.is_empty());
    }

    #[test]
    fn self_overwriting_assign_and_call_handle_take_and_borrow_cleanly() {
        let mut prog = MirProgram::new();
        prog.structs.insert(
            "Packet".into(),
            MirStructDef {
                name: "Packet".into(),
                module_id: "m".into(),
                is_pub: true,
                fields: vec![("label".into(), Ty::Prim(PrimTy::String))],
                is_unique: false,
                is_repr_c: false,
                is_packed: false,
                align: None,
                invariants: vec![],
                discard_fn: None,
            },
        );
        let take_fn = {
            let mut tf = MirFn::new(
                "transform_take",
                "m",
                Ty::Prim(PrimTy::String),
                dummy_span(),
            );
            let tp = tf.alloc_local(Some("x".into()), Ty::Prim(PrimTy::String), false, false);
            tf.params.push(MirParam {
                local: tp,
                name: "x".into(),
                mode: ParamMode::Take,
                ty: Ty::Prim(PrimTy::String),
            });
            tf.set_terminator(
                BlockId(0),
                Terminator::Return(Operand::Move(Place::local(tp))),
            );
            prog.alloc_fn(tf)
        };
        let borrow_fn = {
            let mut bf = MirFn::new(
                "transform_borrow",
                "m",
                Ty::Prim(PrimTy::String),
                dummy_span(),
            );
            let bp = bf.alloc_local(Some("x".into()), Ty::Prim(PrimTy::String), false, false);
            bf.params.push(MirParam {
                local: bp,
                name: "x".into(),
                mode: ParamMode::Borrow,
                ty: Ty::Prim(PrimTy::String),
            });
            bf.set_terminator(
                BlockId(0),
                Terminator::Return(Operand::Const(MirConst::Str("fresh".into()))),
            );
            prog.alloc_fn(bf)
        };

        // 1. `x = transform_take(take x)` -> no spurious Dup(x) / Drop(x).
        let mut f_take = MirFn::new(
            "self_take_call",
            "m",
            Ty::Prim(PrimTy::String),
            dummy_span(),
        );
        let x1 = f_take.alloc_local(Some("x".into()), Ty::Prim(PrimTy::String), true, false);
        let bb1 = f_take.alloc_block();
        f_take.push_stmt(
            BlockId(0),
            MirStmt::Assign(
                Place::local(x1),
                Rvalue::Use(Operand::Const(MirConst::Str("init".into()))),
            ),
        );
        f_take.set_terminator(
            BlockId(0),
            Terminator::Call {
                callee: MirCallee::Fn(take_fn),
                args: vec![MirArg {
                    operand: Operand::Move(Place::local(x1)),
                    inout_place: None,
                }],
                dst: Place::local(x1),
                next_bb: bb1,
                unwind_fail_bb: None,
                span: dummy_span(),
            },
        );
        f_take.set_terminator(bb1, Terminator::Return(Operand::Move(Place::local(x1))));

        // 2. `x = transform_borrow(borrow x)` -> emits `DropOld(x)` in `before_term`.
        let mut f_borrow = MirFn::new(
            "self_borrow_call",
            "m",
            Ty::Prim(PrimTy::String),
            dummy_span(),
        );
        let x2 = f_borrow.alloc_local(Some("x".into()), Ty::Prim(PrimTy::String), true, false);
        let bb2 = f_borrow.alloc_block();
        f_borrow.push_stmt(
            BlockId(0),
            MirStmt::Assign(
                Place::local(x2),
                Rvalue::Use(Operand::Const(MirConst::Str("init".into()))),
            ),
        );
        f_borrow.set_terminator(
            BlockId(0),
            Terminator::Call {
                callee: MirCallee::Fn(borrow_fn),
                args: vec![MirArg {
                    operand: Operand::Copy(Place::local(x2)),
                    inout_place: None,
                }],
                dst: Place::local(x2),
                next_bb: bb2,
                unwind_fail_bb: None,
                span: dummy_span(),
            },
        );
        f_borrow.set_terminator(bb2, Terminator::Return(Operand::Move(Place::local(x2))));

        // 3. `x = x.label` (self-overwriting projected read) -> emits Dup(x) then DropOld(x) in after_stmt.
        let pkt_ty = Ty::Named {
            name: "Packet".into(),
            args: vec![],
        };
        let mut f_proj = MirFn::new("self_proj_assign", "m", pkt_ty.clone(), dummy_span());
        let xp = f_proj.alloc_local(Some("x".into()), pkt_ty.clone(), true, false);
        f_proj.params.push(MirParam {
            local: xp,
            name: "x".into(),
            mode: ParamMode::Take,
            ty: pkt_ty,
        });
        f_proj.push_stmt(
            BlockId(0),
            MirStmt::Assign(
                Place::local(xp),
                Rvalue::Use(Operand::Copy(
                    Place::local(xp).with_projection(Projection::Field("label".into())),
                )),
            ),
        );
        f_proj.set_terminator(
            BlockId(0),
            Terminator::Return(Operand::Move(Place::local(xp))),
        );

        let types = CTypeRegistry::from_program(&prog).expect("types");

        let plan_take = analyze_fn_rc(&prog, &f_take, &types);
        assert_eq!(plan_take.total_rc_ops, 0);

        let plan_borrow = analyze_fn_rc(&prog, &f_borrow, &types);
        assert_eq!(plan_borrow.total_rc_ops, 1);
        assert_eq!(
            plan_borrow.blocks[&BlockId(0)].before_term,
            vec![RcOp::DropOld(x2)]
        );

        let plan_proj = analyze_fn_rc(&prog, &f_proj, &types);
        let xp_label = Place::local(xp).with_projection(Projection::Field("label".into()));
        assert_eq!(plan_proj.total_rc_ops, 2);
        assert_eq!(
            plan_proj.blocks[&BlockId(0)].before_stmt.get(&0),
            Some(&vec![RcOp::DupPlace(xp_label)])
        );
        assert_eq!(
            plan_proj.blocks[&BlockId(0)].after_stmt.get(&0),
            Some(&vec![RcOp::DropOld(xp)])
        );
    }

    #[test]
    fn return_projected_place_records_after_term_drops_and_dup_place() {
        let mut prog = MirProgram::new();
        prog.structs.insert(
            "Header".into(),
            MirStructDef {
                name: "Header".into(),
                module_id: "m".into(),
                is_pub: true,
                fields: vec![("magic".into(), Ty::Prim(PrimTy::U32))],
                is_unique: false,
                is_repr_c: true,
                is_packed: false,
                align: None,
                invariants: vec![],
                discard_fn: None,
            },
        );
        prog.structs.insert(
            "Packet".into(),
            MirStructDef {
                name: "Packet".into(),
                module_id: "m".into(),
                is_pub: true,
                fields: vec![
                    (
                        "hdr".into(),
                        Ty::Named {
                            name: "Header".into(),
                            args: vec![],
                        },
                    ),
                    ("label".into(), Ty::Prim(PrimTy::String)),
                ],
                is_unique: false,
                is_repr_c: false,
                is_packed: false,
                align: None,
                invariants: vec![],
                discard_fn: None,
            },
        );
        let pkt_ty = Ty::Named {
            name: "Packet".into(),
            args: vec![],
        };

        // 1. `return p.hdr.magic` (Copy field out of dead `take` Packet `p`).
        let mut f_copy = MirFn::new("ret_magic", "m", Ty::Prim(PrimTy::U32), dummy_span());
        let p1 = f_copy.alloc_local(Some("p".into()), pkt_ty.clone(), false, false);
        f_copy.params.push(MirParam {
            local: p1,
            name: "p".into(),
            mode: ParamMode::Take,
            ty: pkt_ty.clone(),
        });
        f_copy.set_terminator(
            BlockId(0),
            Terminator::Return(Operand::Copy(
                Place::local(p1)
                    .with_projection(Projection::Field("hdr".into()))
                    .with_projection(Projection::Field("magic".into())),
            )),
        );

        // 2. `return p.label` (RC String field out of dead `take` Packet `p`).
        let mut f_rc = MirFn::new("ret_label", "m", Ty::Prim(PrimTy::String), dummy_span());
        let p2 = f_rc.alloc_local(Some("p".into()), pkt_ty.clone(), false, false);
        f_rc.params.push(MirParam {
            local: p2,
            name: "p".into(),
            mode: ParamMode::Take,
            ty: pkt_ty,
        });
        f_rc.set_terminator(
            BlockId(0),
            Terminator::Return(Operand::Copy(
                Place::local(p2).with_projection(Projection::Field("label".into())),
            )),
        );

        let types = CTypeRegistry::from_program(&prog).expect("types");

        let plan_copy = analyze_fn_rc(&prog, &f_copy, &types);
        let bb0_copy = &plan_copy.blocks[&BlockId(0)];
        assert_eq!(bb0_copy.after_term_drops, vec![p1]);
        assert_eq!(plan_copy.total_rc_ops, 1);

        let plan_rc = analyze_fn_rc(&prog, &f_rc, &types);
        let bb0_rc = &plan_rc.blocks[&BlockId(0)];
        let p2_label = Place::local(p2).with_projection(Projection::Field("label".into()));
        assert_eq!(bb0_rc.before_term, vec![RcOp::DupPlace(p2_label)]);
        assert_eq!(bb0_rc.after_term_drops, vec![p2]);
        assert_eq!(plan_rc.total_rc_ops, 2);
    }

    #[test]
    fn dup_place_emitted_for_projected_rc_places_in_all_consuming_positions() {
        let mut prog = MirProgram::new();
        prog.structs.insert(
            "Packet".into(),
            MirStructDef {
                name: "Packet".into(),
                module_id: "m".into(),
                is_pub: true,
                fields: vec![("label".into(), Ty::Prim(PrimTy::String))],
                is_unique: false,
                is_repr_c: false,
                is_packed: false,
                align: None,
                invariants: vec![],
                discard_fn: None,
            },
        );
        let pkt_ty = Ty::Named {
            name: "Packet".into(),
            args: vec![],
        };
        let take_str_fn = {
            let mut tf = MirFn::new("take_str", "m", Ty::Prim(PrimTy::Usize), dummy_span());
            let tp = tf.alloc_local(Some("s".into()), Ty::Prim(PrimTy::String), false, false);
            tf.params.push(MirParam {
                local: tp,
                name: "s".into(),
                mode: ParamMode::Take,
                ty: Ty::Prim(PrimTy::String),
            });
            tf.set_terminator(
                BlockId(0),
                Terminator::Return(Operand::Const(MirConst::Int(1, Ty::Prim(PrimTy::Usize)))),
            );
            prog.alloc_fn(tf)
        };

        // 1. `fn f(take p: Packet) -> usize { return take_str(p.label) }` -> DupPlace + Drop(p).
        let mut f_take = MirFn::new("f_take", "m", Ty::Prim(PrimTy::Usize), dummy_span());
        let p1 = f_take.alloc_local(Some("p".into()), pkt_ty.clone(), false, false);
        f_take.params.push(MirParam {
            local: p1,
            name: "p".into(),
            mode: ParamMode::Take,
            ty: pkt_ty.clone(),
        });
        let r1 = f_take.alloc_local(None, Ty::Prim(PrimTy::Usize), false, false);
        let bb1 = f_take.alloc_block();
        let p1_label = Place::local(p1).with_projection(Projection::Field("label".into()));
        f_take.set_terminator(
            BlockId(0),
            Terminator::Call {
                callee: MirCallee::Fn(take_str_fn),
                args: vec![MirArg {
                    operand: Operand::Copy(p1_label.clone()),
                    inout_place: None,
                }],
                dst: Place::local(r1),
                next_bb: bb1,
                unwind_fail_bb: None,
                span: dummy_span(),
            },
        );
        f_take.set_terminator(bb1, Terminator::Return(Operand::Move(Place::local(r1))));

        // 2. `fn g(p: Packet) -> usize { return take_str(p.label) }` -> DupPlace, NO Drop(p).
        let mut g_borrow = MirFn::new("g_borrow", "m", Ty::Prim(PrimTy::Usize), dummy_span());
        let p2 = g_borrow.alloc_local(Some("p".into()), pkt_ty.clone(), false, false);
        g_borrow.params.push(MirParam {
            local: p2,
            name: "p".into(),
            mode: ParamMode::Borrow,
            ty: pkt_ty.clone(),
        });
        let r2 = g_borrow.alloc_local(None, Ty::Prim(PrimTy::Usize), false, false);
        let bb2 = g_borrow.alloc_block();
        let p2_label = Place::local(p2).with_projection(Projection::Field("label".into()));
        g_borrow.set_terminator(
            BlockId(0),
            Terminator::Call {
                callee: MirCallee::Fn(take_str_fn),
                args: vec![MirArg {
                    operand: Operand::Copy(p2_label.clone()),
                    inout_place: None,
                }],
                dst: Place::local(r2),
                next_bb: bb2,
                unwind_fail_bb: None,
                span: dummy_span(),
            },
        );
        g_borrow.set_terminator(bb2, Terminator::Return(Operand::Move(Place::local(r2))));

        // 3. `fn h(take p: Packet)` building `(p.label, "ok")` and `Some(p.label)` -> DupPlace on both.
        let pair_ty = Ty::Tuple(vec![Ty::Prim(PrimTy::String), Ty::Prim(PrimTy::String)]);
        let opt_ty = Ty::Named {
            name: "Option".into(),
            args: vec![Ty::Prim(PrimTy::String)],
        };
        let mut h = MirFn::new("h_aggs", "m", pair_ty.clone(), dummy_span());
        let p3 = h.alloc_local(Some("p".into()), pkt_ty.clone(), false, false);
        h.params.push(MirParam {
            local: p3,
            name: "p".into(),
            mode: ParamMode::Take,
            ty: pkt_ty,
        });
        let opt_l = h.alloc_local(None, opt_ty.clone(), false, false);
        let pair_l = h.alloc_local(None, pair_ty.clone(), false, false);
        let p3_label = Place::local(p3).with_projection(Projection::Field("label".into()));
        h.push_stmt(
            BlockId(0),
            MirStmt::Assign(
                Place::local(opt_l),
                Rvalue::WrapOption(Some(Operand::Copy(p3_label.clone()))),
            ),
        );
        h.push_stmt(
            BlockId(0),
            MirStmt::Assign(
                Place::local(pair_l),
                Rvalue::Tuple(vec![
                    Operand::Copy(p3_label.clone()),
                    Operand::Const(MirConst::Str("ok".into())),
                ]),
            ),
        );
        h.set_terminator(
            BlockId(0),
            Terminator::Return(Operand::Move(Place::local(pair_l))),
        );

        // 4. `Slice<String>` (Copy handle containing RC element) -> fast path NOT skipped, DupPlace emitted.
        let slice_str_ty = Ty::Named {
            name: "Slice".into(),
            args: vec![Ty::Prim(PrimTy::String)],
        };
        let mut k_slice = MirFn::new("k_slice", "m", Ty::Prim(PrimTy::Usize), dummy_span());
        let xs = k_slice.alloc_local(Some("xs".into()), slice_str_ty.clone(), false, false);
        k_slice.params.push(MirParam {
            local: xs,
            name: "xs".into(),
            mode: ParamMode::Borrow,
            ty: slice_str_ty,
        });
        let rk = k_slice.alloc_local(None, Ty::Prim(PrimTy::Usize), false, false);
        let bbk = k_slice.alloc_block();
        let xs_0 = Place::local(xs).with_projection(Projection::Index(Operand::Const(
            MirConst::Int(0, Ty::Prim(PrimTy::Usize)),
        )));
        k_slice.set_terminator(
            BlockId(0),
            Terminator::Call {
                callee: MirCallee::Fn(take_str_fn),
                args: vec![MirArg {
                    operand: Operand::Copy(xs_0.clone()),
                    inout_place: None,
                }],
                dst: Place::local(rk),
                next_bb: bbk,
                unwind_fail_bb: None,
                span: dummy_span(),
            },
        );
        k_slice.set_terminator(bbk, Terminator::Return(Operand::Move(Place::local(rk))));

        let mut types = CTypeRegistry::from_program(&prog).expect("types");
        types.c_type(&pair_ty);
        types.c_type(&opt_ty);

        let plan_f = analyze_fn_rc(&prog, &f_take, &types);
        assert_eq!(
            plan_f.blocks[&BlockId(0)].before_term,
            vec![RcOp::DupPlace(p1_label)]
        );
        assert_eq!(
            plan_f.blocks[&BlockId(0)].edge_drops.get(&bb1),
            Some(&vec![p1])
        );
        assert_eq!(plan_f.total_rc_ops, 2);

        let plan_g = analyze_fn_rc(&prog, &g_borrow, &types);
        assert_eq!(
            plan_g.blocks[&BlockId(0)].before_term,
            vec![RcOp::DupPlace(p2_label)]
        );
        assert!(plan_g.blocks[&BlockId(0)].edge_drops.is_empty());
        assert_eq!(plan_g.total_rc_ops, 1);

        let plan_h = analyze_fn_rc(&prog, &h, &types);
        assert_eq!(
            plan_h.blocks[&BlockId(0)].before_stmt.get(&0),
            Some(&vec![RcOp::DupPlace(p3_label.clone())])
        );
        assert_eq!(
            plan_h.blocks[&BlockId(0)].after_stmt.get(&0),
            Some(&vec![RcOp::Drop(opt_l)])
        );
        assert_eq!(
            plan_h.blocks[&BlockId(0)].before_stmt.get(&1),
            Some(&vec![RcOp::DupPlace(p3_label)])
        );
        assert_eq!(
            plan_h.blocks[&BlockId(0)].after_stmt.get(&1),
            Some(&vec![RcOp::Drop(p3)])
        );
        assert_eq!(plan_h.total_rc_ops, 4);

        let plan_k = analyze_fn_rc(&prog, &k_slice, &types);
        assert_eq!(
            plan_k.blocks[&BlockId(0)].before_term,
            vec![RcOp::DupPlace(xs_0)]
        );
        assert_eq!(plan_k.total_rc_ops, 1);
    }

    #[test]
    fn call_unwind_edge_is_consistent_for_written_dst() {
        let mut f = MirFn::new("fallible_call", "m", Ty::Prim(PrimTy::String), dummy_span());
        let dst = f.alloc_local(None, Ty::Prim(PrimTy::String), false, false);
        let ok_bb = f.alloc_block();
        let fail_bb = f.alloc_block();

        f.set_terminator(
            BlockId(0),
            Terminator::Call {
                callee: MirCallee::Fn(MirFnId(1)),
                args: vec![],
                dst: Place::local(dst),
                next_bb: ok_bb,
                unwind_fail_bb: Some(fail_bb),
                span: dummy_span(),
            },
        );
        // `ok_bb` uses `dst` (returned), while `fail_bb` ignores `dst` and fails with a const.
        // Because `faro-mir` writes the error value into `dst` on `unwind_fail_bb`, `edge_drops`
        // drops unused `dst` on `fail_bb` (and NOT on `ok_bb`).
        f.set_terminator(ok_bb, Terminator::Return(Operand::Move(Place::local(dst))));
        f.set_terminator(
            fail_bb,
            Terminator::Fail(Operand::Const(MirConst::Str("err".into()))),
        );

        let prog = MirProgram::new();
        let types = CTypeRegistry::new();
        let plan = analyze_fn_rc(&prog, &f, &types);
        let bb0 = &plan.blocks[&BlockId(0)];
        assert_eq!(bb0.edge_drops.get(&fail_bb), Some(&vec![dst]));
        assert!(!bb0.edge_drops.contains_key(&ok_bb));
        assert_eq!(plan.total_rc_ops, 1);
    }

    #[test]
    fn projected_rc_place_overwrites_emit_drop_place_or_drop_old_place() {
        let mut prog = MirProgram::new();
        prog.structs.insert(
            "Packet".into(),
            MirStructDef {
                name: "Packet".into(),
                module_id: "m".into(),
                is_pub: true,
                fields: vec![("label".into(), Ty::Prim(PrimTy::String))],
                is_unique: false,
                is_repr_c: false,
                is_packed: false,
                align: None,
                invariants: vec![],
                discard_fn: None,
            },
        );
        let pkt_ty = Ty::Named {
            name: "Packet".into(),
            args: vec![],
        };
        let borrow_fn = {
            let mut bf = MirFn::new(
                "label_from_pkt",
                "m",
                Ty::Prim(PrimTy::String),
                dummy_span(),
            );
            let bp = bf.alloc_local(Some("p".into()), pkt_ty.clone(), false, false);
            bf.params.push(MirParam {
                local: bp,
                name: "p".into(),
                mode: ParamMode::Borrow,
                ty: pkt_ty.clone(),
            });
            bf.set_terminator(
                BlockId(0),
                Terminator::Return(Operand::Const(MirConst::Str("derived".into()))),
            );
            prog.alloc_fn(bf)
        };
        let fresh_fn = {
            let mut ff = MirFn::new("fresh_label", "m", Ty::Prim(PrimTy::String), dummy_span());
            ff.set_terminator(
                BlockId(0),
                Terminator::Return(Operand::Const(MirConst::Str("fresh".into()))),
            );
            prog.alloc_fn(ff)
        };

        // 1. `p.label = "new"` -> emits `DropPlace(p.label)` in `before_stmt`.
        let mut f_const = MirFn::new("proj_const_overwrite", "m", pkt_ty.clone(), dummy_span());
        let p1 = f_const.alloc_local(Some("p".into()), pkt_ty.clone(), true, false);
        f_const.params.push(MirParam {
            local: p1,
            name: "p".into(),
            mode: ParamMode::Take,
            ty: pkt_ty.clone(),
        });
        let p1_label = Place::local(p1).with_projection(Projection::Field("label".into()));
        f_const.push_stmt(
            BlockId(0),
            MirStmt::Assign(
                p1_label.clone(),
                Rvalue::Use(Operand::Const(MirConst::Str("new".into()))),
            ),
        );
        f_const.set_terminator(
            BlockId(0),
            Terminator::Return(Operand::Move(Place::local(p1))),
        );

        // 2. `p.label = p.label` -> emits `DupPlace(p.label)` in `before_stmt` and
        //    `DropOldPlace(p.label)` in `after_stmt` (never `DropPlace` before eval).
        let mut f_self_rhs = MirFn::new("proj_self_rhs", "m", pkt_ty.clone(), dummy_span());
        let p2 = f_self_rhs.alloc_local(Some("p".into()), pkt_ty.clone(), true, false);
        f_self_rhs.params.push(MirParam {
            local: p2,
            name: "p".into(),
            mode: ParamMode::Take,
            ty: pkt_ty.clone(),
        });
        let p2_label = Place::local(p2).with_projection(Projection::Field("label".into()));
        f_self_rhs.push_stmt(
            BlockId(0),
            MirStmt::Assign(
                p2_label.clone(),
                Rvalue::Use(Operand::Copy(p2_label.clone())),
            ),
        );
        f_self_rhs.set_terminator(
            BlockId(0),
            Terminator::Return(Operand::Move(Place::local(p2))),
        );

        // 3. `p.label = label_from_pkt(borrow p)` -> emits `DropOldPlace(p.label)` in `before_term`.
        let mut f_call_borrow = MirFn::new("proj_call_borrow", "m", pkt_ty.clone(), dummy_span());
        let p3 = f_call_borrow.alloc_local(Some("p".into()), pkt_ty.clone(), true, false);
        f_call_borrow.params.push(MirParam {
            local: p3,
            name: "p".into(),
            mode: ParamMode::Take,
            ty: pkt_ty.clone(),
        });
        let bb3 = f_call_borrow.alloc_block();
        let p3_label = Place::local(p3).with_projection(Projection::Field("label".into()));
        f_call_borrow.set_terminator(
            BlockId(0),
            Terminator::Call {
                callee: MirCallee::Fn(borrow_fn),
                args: vec![MirArg {
                    operand: Operand::Copy(Place::local(p3)),
                    inout_place: None,
                }],
                dst: p3_label.clone(),
                next_bb: bb3,
                unwind_fail_bb: None,
                span: dummy_span(),
            },
        );
        f_call_borrow.set_terminator(bb3, Terminator::Return(Operand::Move(Place::local(p3))));

        // 4. `p.label = fresh_label()` -> emits `DropPlace(p.label)` in `before_term`.
        let mut f_call_fresh = MirFn::new("proj_call_fresh", "m", pkt_ty.clone(), dummy_span());
        let p4 = f_call_fresh.alloc_local(Some("p".into()), pkt_ty.clone(), true, false);
        f_call_fresh.params.push(MirParam {
            local: p4,
            name: "p".into(),
            mode: ParamMode::Take,
            ty: pkt_ty,
        });
        let bb4 = f_call_fresh.alloc_block();
        let p4_label = Place::local(p4).with_projection(Projection::Field("label".into()));
        f_call_fresh.set_terminator(
            BlockId(0),
            Terminator::Call {
                callee: MirCallee::Fn(fresh_fn),
                args: vec![],
                dst: p4_label.clone(),
                next_bb: bb4,
                unwind_fail_bb: None,
                span: dummy_span(),
            },
        );
        f_call_fresh.set_terminator(bb4, Terminator::Return(Operand::Move(Place::local(p4))));

        let types = CTypeRegistry::from_program(&prog).expect("types");

        let plan_const = analyze_fn_rc(&prog, &f_const, &types);
        assert_eq!(
            plan_const.blocks[&BlockId(0)].before_stmt.get(&0),
            Some(&vec![RcOp::DropPlace(p1_label)])
        );
        assert!(!plan_const.blocks[&BlockId(0)].after_stmt.contains_key(&0));
        assert_eq!(plan_const.total_rc_ops, 1);

        let plan_self = analyze_fn_rc(&prog, &f_self_rhs, &types);
        assert_eq!(
            plan_self.blocks[&BlockId(0)].before_stmt.get(&0),
            Some(&vec![RcOp::DupPlace(p2_label.clone())])
        );
        assert_eq!(
            plan_self.blocks[&BlockId(0)].after_stmt.get(&0),
            Some(&vec![RcOp::DropOldPlace(p2_label)])
        );
        assert_eq!(plan_self.total_rc_ops, 2);

        let plan_borrow = analyze_fn_rc(&prog, &f_call_borrow, &types);
        assert_eq!(
            plan_borrow.blocks[&BlockId(0)].before_term,
            vec![RcOp::DropOldPlace(p3_label)]
        );
        assert_eq!(plan_borrow.total_rc_ops, 1);

        let plan_fresh = analyze_fn_rc(&prog, &f_call_fresh, &types);
        assert_eq!(
            plan_fresh.blocks[&BlockId(0)].before_term,
            vec![RcOp::DropPlace(p4_label)]
        );
        assert_eq!(plan_fresh.total_rc_ops, 1);
    }

    #[test]
    fn cap_op_call_accounts_for_self_param_offset() {
        let mut prog = MirProgram::new();
        let handler_ty = Ty::Named {
            name: "ConsoleLog".into(),
            args: vec![],
        };
        prog.structs.insert(
            "ConsoleLog".into(),
            MirStructDef {
                name: "ConsoleLog".into(),
                module_id: "m".into(),
                is_pub: true,
                fields: vec![],
                is_unique: false,
                is_repr_c: true,
                is_packed: false,
                align: None,
                invariants: vec![],
                discard_fn: None,
            },
        );

        // Cap impl method signature: `(self, take msg: String) -> Unit`
        let mut impl_fn = MirFn::new("ConsoleLog.emit", "m", Ty::Prim(PrimTy::Unit), dummy_span());
        let self_l = impl_fn.alloc_local(Some("self".into()), handler_ty.clone(), false, false);
        let msg_l = impl_fn.alloc_local(Some("msg".into()), Ty::Prim(PrimTy::String), false, false);
        impl_fn.params.push(MirParam {
            local: self_l,
            name: "self".into(),
            mode: ParamMode::Borrow,
            ty: handler_ty,
        });
        impl_fn.params.push(MirParam {
            local: msg_l,
            name: "msg".into(),
            mode: ParamMode::Take,
            ty: Ty::Prim(PrimTy::String),
        });
        impl_fn.set_terminator(
            BlockId(0),
            Terminator::Return(Operand::Const(MirConst::Unit)),
        );
        let impl_fn_id = prog.alloc_fn(impl_fn);
        prog.cap_impls
            .entry(("Logger".into(), "ConsoleLog".into()))
            .or_default()
            .insert("emit".into(), impl_fn_id);

        // 1. Last-use `Logger.emit(s)`: arg 0 is `ParamMode::Take`, so `s` is consumed cleanly
        //    with zero `Dup` and zero `Drop`.
        let mut f_last = MirFn::new("cap_last_use", "m", Ty::Prim(PrimTy::Unit), dummy_span());
        let s1 = f_last.alloc_local(Some("s".into()), Ty::Prim(PrimTy::String), false, false);
        let r1 = f_last.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
        let bb1 = f_last.alloc_block();
        f_last.push_stmt(
            BlockId(0),
            MirStmt::Assign(
                Place::local(s1),
                Rvalue::Use(Operand::Const(MirConst::Str("hello".into()))),
            ),
        );
        f_last.set_terminator(
            BlockId(0),
            Terminator::Call {
                callee: MirCallee::CapOp {
                    cap_name: "Logger".into(),
                    op_name: "emit".into(),
                },
                args: vec![MirArg {
                    operand: Operand::Move(Place::local(s1)),
                    inout_place: None,
                }],
                dst: Place::local(r1),
                next_bb: bb1,
                unwind_fail_bb: None,
                span: dummy_span(),
            },
        );
        f_last.set_terminator(bb1, Terminator::Return(Operand::Const(MirConst::Unit)));

        // 2. Reused after `Logger.emit(s)`: arg 0 is `ParamMode::Take` and `s` is live afterward,
        //    so `Dup(s)` is emitted before the call.
        let mut f_reused = MirFn::new("cap_reused", "m", Ty::Prim(PrimTy::String), dummy_span());
        let s2 = f_reused.alloc_local(Some("s".into()), Ty::Prim(PrimTy::String), false, false);
        let r2 = f_reused.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
        let bb2 = f_reused.alloc_block();
        f_reused.push_stmt(
            BlockId(0),
            MirStmt::Assign(
                Place::local(s2),
                Rvalue::Use(Operand::Const(MirConst::Str("hello".into()))),
            ),
        );
        f_reused.set_terminator(
            BlockId(0),
            Terminator::Call {
                callee: MirCallee::CapOp {
                    cap_name: "Logger".into(),
                    op_name: "emit".into(),
                },
                args: vec![MirArg {
                    operand: Operand::Copy(Place::local(s2)),
                    inout_place: None,
                }],
                dst: Place::local(r2),
                next_bb: bb2,
                unwind_fail_bb: None,
                span: dummy_span(),
            },
        );
        f_reused.set_terminator(bb2, Terminator::Return(Operand::Move(Place::local(s2))));

        let types = CTypeRegistry::from_program(&prog).expect("types");

        let plan_last = analyze_fn_rc(&prog, &f_last, &types);
        assert_eq!(plan_last.total_rc_ops, 0);

        let plan_reused = analyze_fn_rc(&prog, &f_reused, &types);
        assert_eq!(
            plan_reused.blocks[&BlockId(0)].before_term,
            vec![RcOp::Dup(s2)]
        );
        assert_eq!(plan_reused.total_rc_ops, 1);
    }

    #[test]
    fn projected_write_with_borrowed_slice_rhs_emits_drop_old_place() {
        let mut prog = MirProgram::new();
        let vec_str_ty = Ty::Named {
            name: "Vec".into(),
            args: vec![Ty::Prim(PrimTy::String)],
        };
        let slice_str_ty = Ty::Named {
            name: "Slice".into(),
            args: vec![Ty::Prim(PrimTy::String)],
        };

        let mut slice_fn = MirFn::new("read_slice", "m", Ty::Prim(PrimTy::String), dummy_span());
        let p_sl = slice_fn.alloc_local(Some("sl".into()), slice_str_ty.clone(), false, false);
        slice_fn.params.push(MirParam {
            local: p_sl,
            name: "sl".into(),
            mode: ParamMode::Borrow,
            ty: slice_str_ty.clone(),
        });
        slice_fn.set_terminator(
            BlockId(0),
            Terminator::Return(Operand::Const(MirConst::Str("ok".into()))),
        );
        let read_slice_id = prog.alloc_fn(slice_fn);

        // 1. `v[0] = sl[0]` where `sl = v.as_slice()`: must emit `DupPlace(sl[0])` in `before_stmt`
        //    and `DropOldPlace(v[0])` in `after_stmt` (never `DropPlace(v[0])`).
        let mut f_assign = MirFn::new("assign_from_slice", "m", vec_str_ty.clone(), dummy_span());
        let v1 = f_assign.alloc_local(Some("v".into()), vec_str_ty.clone(), true, false);
        let sl1 = f_assign.alloc_local(Some("sl".into()), slice_str_ty.clone(), false, false);
        let bb1 = f_assign.alloc_block();
        f_assign.push_stmt(
            BlockId(0),
            MirStmt::Assign(
                Place::local(v1),
                Rvalue::Array(vec![Operand::Const(MirConst::Str("a".into()))]),
            ),
        );
        f_assign.set_terminator(
            BlockId(0),
            Terminator::Call {
                callee: MirCallee::Builtin {
                    target: "Vec".into(),
                    method: "as_slice".into(),
                },
                args: vec![MirArg {
                    operand: Operand::Copy(Place::local(v1)),
                    inout_place: None,
                }],
                dst: Place::local(sl1),
                next_bb: bb1,
                unwind_fail_bb: None,
                span: dummy_span(),
            },
        );
        let v1_idx0 = Place::local(v1).with_projection(Projection::Index(Operand::Const(
            MirConst::Int(0, Ty::Prim(PrimTy::Usize)),
        )));
        let sl1_idx0 = Place::local(sl1).with_projection(Projection::Index(Operand::Const(
            MirConst::Int(0, Ty::Prim(PrimTy::Usize)),
        )));
        f_assign.push_stmt(
            bb1,
            MirStmt::Assign(
                v1_idx0.clone(),
                Rvalue::Use(Operand::Copy(sl1_idx0.clone())),
            ),
        );
        f_assign.set_terminator(bb1, Terminator::Return(Operand::Move(Place::local(v1))));

        // 2. `v[0] = read_slice(sl)` where `sl = v.as_slice()`: must emit `DropOldPlace(v[0])`
        //    in `before_term` (never `DropPlace(v[0])`).
        let mut f_call = MirFn::new("call_from_slice", "m", vec_str_ty.clone(), dummy_span());
        let v2 = f_call.alloc_local(Some("v".into()), vec_str_ty.clone(), true, false);
        let sl2 = f_call.alloc_local(Some("sl".into()), slice_str_ty, false, false);
        let bb2_a = f_call.alloc_block();
        let bb2_b = f_call.alloc_block();
        f_call.push_stmt(
            BlockId(0),
            MirStmt::Assign(
                Place::local(v2),
                Rvalue::Array(vec![Operand::Const(MirConst::Str("a".into()))]),
            ),
        );
        f_call.set_terminator(
            BlockId(0),
            Terminator::Call {
                callee: MirCallee::Builtin {
                    target: "Vec".into(),
                    method: "as_slice".into(),
                },
                args: vec![MirArg {
                    operand: Operand::Copy(Place::local(v2)),
                    inout_place: None,
                }],
                dst: Place::local(sl2),
                next_bb: bb2_a,
                unwind_fail_bb: None,
                span: dummy_span(),
            },
        );
        let v2_idx0 = Place::local(v2).with_projection(Projection::Index(Operand::Const(
            MirConst::Int(0, Ty::Prim(PrimTy::Usize)),
        )));
        f_call.set_terminator(
            bb2_a,
            Terminator::Call {
                callee: MirCallee::Fn(read_slice_id),
                args: vec![MirArg {
                    operand: Operand::Copy(Place::local(sl2)),
                    inout_place: None,
                }],
                dst: v2_idx0.clone(),
                next_bb: bb2_b,
                unwind_fail_bb: None,
                span: dummy_span(),
            },
        );
        f_call.set_terminator(bb2_b, Terminator::Return(Operand::Move(Place::local(v2))));

        let types = CTypeRegistry::from_program(&prog).expect("types");

        let plan_assign = analyze_fn_rc(&prog, &f_assign, &types);
        assert_eq!(
            plan_assign.blocks[&bb1].before_stmt.get(&0),
            Some(&vec![RcOp::DupPlace(sl1_idx0)])
        );
        assert_eq!(
            plan_assign.blocks[&bb1].after_stmt.get(&0),
            Some(&vec![RcOp::DropOldPlace(v1_idx0)])
        );

        let plan_call = analyze_fn_rc(&prog, &f_call, &types);
        assert_eq!(
            plan_call.blocks[&bb2_a].before_term,
            vec![RcOp::DropOldPlace(v2_idx0)]
        );
    }

    #[test]
    fn try_push_and_try_new_populate_auto_propagate_drops() {
        let prog = MirProgram::new();
        let vec_str_ty = Ty::Named {
            name: "Vec".into(),
            args: vec![Ty::Prim(PrimTy::String)],
        };
        let shared_str_ty = Ty::Named {
            name: "Shared".into(),
            args: vec![Ty::Prim(PrimTy::String)],
        };

        let mut f = MirFn::new("fallible_builtins", "m", vec_str_ty.clone(), dummy_span());
        f.is_fallible = true;
        let v = f.alloc_local(Some("v".into()), vec_str_ty.clone(), true, false);
        let live_s = f.alloc_local(Some("s".into()), Ty::Prim(PrimTy::String), false, false);
        let push_res = f.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
        let sh = f.alloc_local(Some("sh".into()), shared_str_ty, false, false);
        let bb1 = f.alloc_block();
        let bb2 = f.alloc_block();

        f.push_stmt(
            BlockId(0),
            MirStmt::Assign(
                Place::local(v),
                Rvalue::Array(vec![Operand::Const(MirConst::Str("a".into()))]),
            ),
        );
        f.push_stmt(
            BlockId(0),
            MirStmt::Assign(
                Place::local(live_s),
                Rvalue::Use(Operand::Const(MirConst::Str("keep".into()))),
            ),
        );
        f.set_terminator(
            BlockId(0),
            Terminator::Call {
                callee: MirCallee::Builtin {
                    target: "Vec".into(),
                    method: "try_push".into(),
                },
                args: vec![
                    MirArg {
                        operand: Operand::Copy(Place::local(v)),
                        inout_place: Some(Place::local(v)),
                    },
                    MirArg {
                        operand: Operand::Const(MirConst::Str("b".into())),
                        inout_place: None,
                    },
                ],
                dst: Place::local(push_res),
                next_bb: bb1,
                unwind_fail_bb: None,
                span: dummy_span(),
            },
        );
        f.set_terminator(
            bb1,
            Terminator::Call {
                callee: MirCallee::Builtin {
                    target: "Shared".into(),
                    method: "try_new".into(),
                },
                args: vec![MirArg {
                    operand: Operand::Move(Place::local(live_s)),
                    inout_place: None,
                }],
                dst: Place::local(sh),
                next_bb: bb2,
                unwind_fail_bb: None,
                span: dummy_span(),
            },
        );
        f.set_terminator(bb2, Terminator::Return(Operand::Move(Place::local(v))));

        let types = CTypeRegistry::from_program(&prog).expect("types");
        let plan = analyze_fn_rc(&prog, &f, &types);
        assert_eq!(
            plan.blocks[&BlockId(0)].auto_propagate_drops,
            vec![v, live_s]
        );
        assert_eq!(plan.blocks[&bb1].auto_propagate_drops, vec![v]);
    }
}

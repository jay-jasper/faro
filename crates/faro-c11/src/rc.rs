//! Perceus reference-counting (RC) and FBIP reuse MIR analysis pass.

use crate::types::{CTypeRegistry, RcKind};
use faro_mir::{
    BlockId, LocalId, MirCallee, MirFn, MirFnId, MirProgram, MirStmt, Operand, Place, Projection,
    Rvalue, Terminator,
};
use faro_syntax::ast::{BinaryOp, ParamMode};
use std::collections::{BTreeMap, BTreeSet};

/// Single Perceus reference-counting or FBIP reuse operation emitted in a [`BlockRcPlan`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RcOp {
    /// Increment / duplicate an owned reference to `LocalId` before a non-last-use read.
    Dup(LocalId),
    /// Decrement / drop an owned reference to `LocalId`.
    Drop(LocalId),
    /// Reuse `src`'s allocation in-place when constructing `dst` (FBIP).
    ResetReuse { src: LocalId, dst: LocalId },
}

/// Per-basic-block Perceus RC and edge-drop schedule.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BlockRcPlan {
    pub before_stmt: BTreeMap<usize, Vec<RcOp>>,
    pub after_stmt: BTreeMap<usize, Vec<RcOp>>,
    pub before_term: Vec<RcOp>,
    pub edge_drops: BTreeMap<BlockId, Vec<LocalId>>,
}

/// Perceus RC and FBIP reuse plan for a single [`MirFn`].
#[derive(Debug, Clone, PartialEq, Eq)]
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
    reads: Vec<ReadAccess>,
}

/// Analyzes every function in `program` and returns a deterministic map of [`FnRcPlan`]s.
pub fn analyze_program_rc(
    program: &MirProgram,
    types: &CTypeRegistry,
) -> BTreeMap<MirFnId, FnRcPlan> {
    program
        .fns
        .iter()
        .map(|func| (func.id, analyze_fn_rc(func, types)))
        .collect()
}

/// Performs Perceus backward liveness, forward drop-aware initialization, and FBIP reuse
/// analysis on `func`.
///
/// Functions with no managed locals (pure `Copy` / non-`Alloc` code) take the fast path and
/// return `total_rc_ops == 0` with an empty block map.
pub fn analyze_fn_rc(func: &MirFn, types: &CTypeRegistry) -> FnRcPlan {
    let non_owned_params: BTreeSet<LocalId> = func
        .params
        .iter()
        .filter(|p| matches!(p.mode, ParamMode::Borrow | ParamMode::Inout))
        .map(|p| p.local)
        .collect();

    let managed_locals: BTreeSet<LocalId> = func
        .locals
        .iter()
        .filter(|l| types.rc_kind(&l.ty) != RcKind::Copy && !non_owned_params.contains(&l.id))
        .map(|l| l.id)
        .collect();

    if managed_locals.is_empty() {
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

    // Precompute per-block statement/terminator effects and successor lists.
    let block_stmt_effects: Vec<Vec<Effects>> = func
        .blocks
        .iter()
        .map(|bb| {
            bb.stmts
                .iter()
                .map(|s| collect_stmt_effects(s, &managed_locals))
                .collect()
        })
        .collect();
    let block_term_effects: Vec<Effects> = func
        .blocks
        .iter()
        .map(|bb| collect_term_effects(&bb.terminator, &managed_locals))
        .collect();
    let block_succs: Vec<Vec<BlockId>> = func
        .blocks
        .iter()
        .map(|bb| unique_successors(&bb.terminator))
        .collect();

    // 1. Backward dataflow liveness over managed_locals.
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
            apply_effects_backward(&block_term_effects[bb_idx], &mut live);
            for eff in block_stmt_effects[bb_idx].iter().rev() {
                apply_effects_backward(eff, &mut live);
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
        apply_effects_backward(&block_term_effects[bb_idx], &mut live);
        let stmt_count = func.blocks[bb_idx].stmts.len();
        let mut afters = vec![BTreeSet::new(); stmt_count];
        for i in (0..stmt_count).rev() {
            afters[i] = live.clone();
            apply_effects_backward(&block_stmt_effects[bb_idx][i], &mut live);
        }
        live_after_stmts.push(afters);
    }

    // 2. Forward drop-aware may-init dataflow over reachable blocks.
    let mut may_init_in: Vec<BTreeSet<LocalId>> = vec![BTreeSet::new(); n_blocks];
    let mut reachable: Vec<bool> = vec![false; n_blocks];
    let entry = func.entry_block().0;
    if entry < n_blocks {
        reachable[entry] = true;
        // Unused `take` parameters are dropped at entry before statement 0.
        may_init_in[entry] = take_params.intersection(&live_in[entry]).copied().collect();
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
                let outcome = analyze_reads(&eff.reads, live_after);
                for l in &outcome.consumed_last_use {
                    init.remove(l);
                }
                for l in &outcome.dead_borrows {
                    init.remove(l);
                }
                if let Some(dst) = eff.def {
                    if live_after.contains(&dst) {
                        init.insert(dst);
                    } else {
                        init.remove(&dst);
                    }
                }
            }

            let term_eff = &block_term_effects[bb_idx];
            let term_outcome = analyze_reads(&term_eff.reads, &live_out[bb_idx]);
            let mut init_after_term_reads = init.clone();
            for l in &term_outcome.consumed_last_use {
                init_after_term_reads.remove(l);
            }
            // If Call overwrites dst and dst is dropped before the call, clear it from
            // `init_after_term_reads` so unwind_fail_bb does not double-drop it.
            if let Terminator::Call {
                dst,
                unwind_fail_bb,
                ..
            } = &bb.terminator
            {
                if dst.projections.is_empty() && managed_locals.contains(&dst.local) {
                    let dst_local = dst.local;
                    let unwind_needs_dst = unwind_fail_bb
                        .and_then(|u| live_in.get(u.0))
                        .is_some_and(|s| s.contains(&dst_local));
                    if init.contains(&dst_local)
                        && !term_outcome.consumed_last_use.contains(&dst_local)
                        && !term_outcome.borrowed_any.contains(&dst_local)
                        && !unwind_needs_dst
                    {
                        init_after_term_reads.remove(&dst_local);
                    }
                }
            }

            for &succ in &block_succs[bb_idx] {
                if succ.0 >= n_blocks {
                    continue;
                }
                let mut succ_init = init_after_term_reads.clone();
                if let Terminator::Call { dst, next_bb, .. } = &bb.terminator {
                    if succ == *next_bb
                        && dst.projections.is_empty()
                        && managed_locals.contains(&dst.local)
                    {
                        succ_init.insert(dst.local);
                    }
                }
                // Edge drops will drop anything not in `live_in[succ]`, so only
                // locals in `live_in[succ]` remain initialized upon entering `succ`.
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

        // Entry drops for completely unused `take` parameters at `bb0`.
        let mut entry_drops: Vec<RcOp> = Vec::new();
        if bb_idx == entry {
            for p in &take_params {
                if !live_in[entry].contains(p) {
                    entry_drops.push(RcOp::Drop(*p));
                }
            }
        }

        for (i, stmt) in bb.stmts.iter().enumerate() {
            let eff = &block_stmt_effects[bb_idx][i];
            let live_after = &live_after_stmts[bb_idx][i];
            let outcome = analyze_reads(&eff.reads, live_after);

            let mut before = Vec::new();
            if i == 0 && !entry_drops.is_empty() {
                before.append(&mut entry_drops);
            }
            for &dup_local in outcome.dups_rev.iter().rev() {
                before.push(RcOp::Dup(dup_local));
            }

            let is_ctor = matches!(
                stmt,
                MirStmt::Assign(_, Rvalue::Struct { .. } | Rvalue::Enum { .. })
            );

            if let Some(dst) = eff.def {
                let overwrite_live =
                    init.contains(&dst) && !outcome.consumed_last_use.contains(&dst);
                if overwrite_live {
                    if is_ctor && !outcome.borrowed_any.contains(&dst) {
                        before.push(RcOp::ResetReuse { src: dst, dst });
                    } else {
                        before.push(RcOp::Drop(dst));
                    }
                } else if is_ctor {
                    let dst_ty = &func.locals[dst.0].ty;
                    if let Some(&src) = outcome.consumed_last_use.iter().find(|&&src| {
                        init.contains(&src)
                            && !outcome.borrowed_any.contains(&src)
                            && &func.locals[src.0].ty == dst_ty
                    }) {
                        before.push(RcOp::ResetReuse { src, dst });
                    }
                }
            }

            if !before.is_empty() {
                total_rc_ops += before.len();
                plan.before_stmt.insert(i, before);
            }

            let mut after_drop_locals: BTreeSet<LocalId> = BTreeSet::new();
            for &l in &outcome.dead_borrows {
                if init.contains(&l) && eff.def != Some(l) {
                    after_drop_locals.insert(l);
                }
            }
            if let Some(dst) = eff.def {
                if !live_after.contains(&dst) {
                    after_drop_locals.insert(dst);
                }
            }
            if !after_drop_locals.is_empty() {
                let after: Vec<RcOp> = after_drop_locals.into_iter().map(RcOp::Drop).collect();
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
                if live_after.contains(&dst) {
                    init.insert(dst);
                } else {
                    init.remove(&dst);
                }
            }
        }

        // Terminator RC actions & edge drops.
        let term_eff = &block_term_effects[bb_idx];
        let term_outcome = analyze_reads(&term_eff.reads, &live_out[bb_idx]);

        if !entry_drops.is_empty() {
            plan.before_term.extend(entry_drops);
        }
        for &dup_local in term_outcome.dups_rev.iter().rev() {
            plan.before_term.push(RcOp::Dup(dup_local));
        }

        let mut init_after_term_reads = init.clone();
        for l in &term_outcome.consumed_last_use {
            init_after_term_reads.remove(l);
        }

        if let Terminator::Call {
            dst,
            unwind_fail_bb,
            ..
        } = &bb.terminator
        {
            if dst.projections.is_empty() && managed_locals.contains(&dst.local) {
                let dst_local = dst.local;
                let unwind_needs_dst = unwind_fail_bb
                    .and_then(|u| live_in.get(u.0))
                    .is_some_and(|s| s.contains(&dst_local));
                if init.contains(&dst_local)
                    && !term_outcome.consumed_last_use.contains(&dst_local)
                    && !term_outcome.borrowed_any.contains(&dst_local)
                    && !unwind_needs_dst
                {
                    plan.before_term.push(RcOp::Drop(dst_local));
                    init_after_term_reads.remove(&dst_local);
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
                if let Terminator::Call { dst, next_bb, .. } = &bb.terminator {
                    if succ == *next_bb
                        && dst.projections.is_empty()
                        && managed_locals.contains(&dst.local)
                    {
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
    dead_borrows: BTreeSet<LocalId>,
    borrowed_any: BTreeSet<LocalId>,
}

fn analyze_reads(reads: &[ReadAccess], live_after: &BTreeSet<LocalId>) -> ReadOutcome {
    let mut live = live_after.clone();
    let mut dups_rev = Vec::new();
    let mut consumed_last_use = BTreeSet::new();
    let mut dead_borrows = BTreeSet::new();
    let mut borrowed_any = BTreeSet::new();

    for read in reads.iter().rev() {
        match read.kind {
            ReadKind::Consume => {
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
        dead_borrows,
        borrowed_any,
    }
}

fn apply_effects_backward(eff: &Effects, live: &mut BTreeSet<LocalId>) {
    if let Some(d) = eff.def {
        live.remove(&d);
    }
    for r in &eff.reads {
        live.insert(r.local);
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

fn collect_stmt_effects(stmt: &MirStmt, managed: &BTreeSet<LocalId>) -> Effects {
    let mut eff = Effects::default();
    match stmt {
        MirStmt::Assign(place, rvalue) => {
            collect_rvalue_reads(rvalue, managed, &mut eff.reads);
            if place.projections.is_empty() {
                if managed.contains(&place.local) {
                    eff.def = Some(place.local);
                }
            } else {
                collect_place_borrow_reads(place, managed, &mut eff.reads);
            }
        }
        MirStmt::WriteStatic { value, .. } => {
            collect_operand_reads(value, true, managed, &mut eff.reads);
        }
        MirStmt::PushCap {
            value, inout_place, ..
        } => {
            if let Some(p) = inout_place {
                collect_place_borrow_reads(p, managed, &mut eff.reads);
                collect_operand_reads(value, false, managed, &mut eff.reads);
            } else {
                collect_operand_reads(value, true, managed, &mut eff.reads);
            }
        }
        MirStmt::PopCap | MirStmt::Nop => {}
        MirStmt::ContractCheck { cond, .. } => {
            collect_operand_reads(cond, false, managed, &mut eff.reads);
        }
        MirStmt::InvariantCheck { value, .. } => {
            collect_operand_reads(value, false, managed, &mut eff.reads);
        }
        MirStmt::DiscardUnique { local, .. } => {
            if managed.contains(local) {
                eff.reads.push(ReadAccess {
                    local: *local,
                    kind: ReadKind::Consume,
                });
            }
        }
    }
    eff
}

fn collect_term_effects(term: &Terminator, managed: &BTreeSet<LocalId>) -> Effects {
    let mut eff = Effects::default();
    match term {
        Terminator::Goto(_) | Terminator::Trap { .. } | Terminator::Unreachable => {}
        Terminator::Branch { cond, .. } => {
            collect_operand_reads(cond, false, managed, &mut eff.reads);
        }
        Terminator::Return(op) | Terminator::Fail(op) => {
            collect_operand_reads(op, true, managed, &mut eff.reads);
        }
        Terminator::Call {
            callee, args, dst, ..
        } => {
            if let MirCallee::Indirect(op) = callee {
                collect_operand_reads(op, false, managed, &mut eff.reads);
            }
            for arg in args {
                if let Some(p) = &arg.inout_place {
                    collect_place_borrow_reads(p, managed, &mut eff.reads);
                    collect_operand_reads(&arg.operand, false, managed, &mut eff.reads);
                } else {
                    collect_operand_reads(&arg.operand, true, managed, &mut eff.reads);
                }
            }
            if dst.projections.is_empty() {
                if managed.contains(&dst.local) {
                    eff.def = Some(dst.local);
                }
            } else {
                collect_place_borrow_reads(dst, managed, &mut eff.reads);
            }
        }
    }
    eff
}

fn collect_rvalue_reads(rv: &Rvalue, managed: &BTreeSet<LocalId>, out: &mut Vec<ReadAccess>) {
    match rv {
        Rvalue::Use(op) => collect_operand_reads(op, true, managed, out),
        Rvalue::Unary(_, op) => collect_operand_reads(op, false, managed, out),
        Rvalue::Binary(op, lhs, rhs) => {
            let consuming = matches!(op, BinaryOp::Range);
            collect_operand_reads(lhs, consuming, managed, out);
            collect_operand_reads(rhs, consuming, managed, out);
        }
        Rvalue::Tuple(ops) | Rvalue::Array(ops) => {
            for op in ops {
                collect_operand_reads(op, true, managed, out);
            }
        }
        Rvalue::ArrayRepeat { elem, count } => {
            collect_operand_reads(elem, true, managed, out);
            collect_operand_reads(count, false, managed, out);
        }
        Rvalue::Struct { fields, .. } => {
            for (_, op) in fields {
                collect_operand_reads(op, true, managed, out);
            }
        }
        Rvalue::Enum { fields, .. } => {
            for op in fields {
                collect_operand_reads(op, true, managed, out);
            }
        }
        Rvalue::WrapOption(Some(op)) | Rvalue::WrapResult { value: op, .. } => {
            collect_operand_reads(op, true, managed, out);
        }
        Rvalue::Closure { captures, .. } => {
            for (_, op) in captures {
                collect_operand_reads(op, true, managed, out);
            }
        }
        Rvalue::PlaceRef { place, .. } => collect_place_borrow_reads(place, managed, out),
        Rvalue::Len(op)
        | Rvalue::Discriminant(op)
        | Rvalue::ExtractField { base: op, .. }
        | Rvalue::MatchTest { scrutinee: op, .. } => {
            collect_operand_reads(op, false, managed, out);
        }
        Rvalue::WrapOption(None)
        | Rvalue::ReadStatic(_)
        | Rvalue::ReadConst(_)
        | Rvalue::ReadOld(_) => {}
    }
}

fn collect_operand_reads(
    op: &Operand,
    consuming: bool,
    managed: &BTreeSet<LocalId>,
    out: &mut Vec<ReadAccess>,
) {
    match op {
        Operand::Copy(place) | Operand::Move(place) => {
            for proj in &place.projections {
                if let Projection::Index(idx_op) = proj {
                    collect_operand_reads(idx_op, false, managed, out);
                }
            }
            if managed.contains(&place.local) {
                let kind = if place.projections.is_empty() && consuming {
                    ReadKind::Consume
                } else {
                    ReadKind::Borrow
                };
                out.push(ReadAccess {
                    local: place.local,
                    kind,
                });
            }
        }
        Operand::Const(_) => {}
    }
}

fn collect_place_borrow_reads(
    place: &Place,
    managed: &BTreeSet<LocalId>,
    out: &mut Vec<ReadAccess>,
) {
    for proj in &place.projections {
        if let Projection::Index(idx_op) = proj {
            collect_operand_reads(idx_op, false, managed, out);
        }
    }
    if managed.contains(&place.local) {
        out.push(ReadAccess {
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

        let types = CTypeRegistry::new();
        let plan = analyze_fn_rc(&f, &types);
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

        let types = CTypeRegistry::new();
        let plan = analyze_fn_rc(&f, &types);
        assert_eq!(plan.managed_locals, BTreeSet::from([s]));
        assert_eq!(plan.total_rc_ops, 0);
        let bb0 = &plan.blocks[&BlockId(0)];
        assert!(bb0.before_stmt.is_empty());
        assert!(bb0.after_stmt.is_empty());
        assert!(bb0.before_term.is_empty());
        assert!(bb0.edge_drops.is_empty());
    }

    #[test]
    fn multi_use_string_in_tuple_and_two_calls_dups_first_and_moves_last() {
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
        let plan = analyze_fn_rc(&f, &types);
        assert_eq!(plan.total_rc_ops, 1);
        let bb0 = &plan.blocks[&BlockId(0)];
        assert_eq!(bb0.before_stmt.get(&1), Some(&vec![RcOp::Dup(s)]));
        assert!(bb0.after_stmt.is_empty());
        assert!(bb0.before_term.is_empty());

        // Two sequential calls consuming the same String `x`.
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
                callee: MirCallee::Fn(MirFnId(99)),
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
                callee: MirCallee::Fn(MirFnId(99)),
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

        let plan_g = analyze_fn_rc(&g, &types);
        assert_eq!(plan_g.total_rc_ops, 1);
        assert_eq!(plan_g.blocks[&BlockId(0)].before_term, vec![RcOp::Dup(x)]);
        assert!(plan_g.blocks[&bb1].before_term.is_empty());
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

        let types = CTypeRegistry::new();
        let plan = analyze_fn_rc(&f, &types);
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

        let types = CTypeRegistry::new();
        let plan = analyze_fn_rc(&f, &types);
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
        // Case A: take param `s` is borrowed (e.g. len) or live before reassignment -> drops old `s`.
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

        let types = CTypeRegistry::new();
        let plan = analyze_fn_rc(&f, &types);
        assert_eq!(plan.total_rc_ops, 1);
        let bb0 = &plan.blocks[&BlockId(0)];
        // Old `s` is dropped immediately after `len(s)` before `s = "second"`.
        assert_eq!(bb0.after_stmt.get(&1), Some(&vec![RcOp::Drop(s)]));

        // Case B: live `take` param `p` overwritten on branch where `p` was live-in.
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

        let plan_g = analyze_fn_rc(&g, &types);
        assert_eq!(plan_g.total_rc_ops, 1);
        assert_eq!(
            plan_g.blocks[&BlockId(0)].before_stmt.get(&0),
            Some(&vec![RcOp::Drop(p)])
        );
    }

    #[test]
    fn fbip_reset_reuse_detected_on_struct_overwrite() {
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
                invariants: vec![],
                discard_fn: None,
            },
        );
        let boxed_ty = Ty::Named {
            name: "Boxed".into(),
            args: vec![],
        };
        let mut f = MirFn::new("reuse_struct", "m", boxed_ty.clone(), dummy_span());
        let p = f.alloc_local(Some("p".into()), boxed_ty.clone(), true, false);
        f.params.push(MirParam {
            local: p,
            name: "p".into(),
            mode: ParamMode::Take,
            ty: boxed_ty.clone(),
        });
        let q = f.alloc_local(Some("q".into()), boxed_ty, false, false);
        let bb1 = f.alloc_block();
        let cond = f.alloc_local(Some("c".into()), Ty::Prim(PrimTy::Bool), false, false);
        f.params.push(MirParam {
            local: cond,
            name: "c".into(),
            mode: ParamMode::Borrow,
            ty: Ty::Prim(PrimTy::Bool),
        });

        // `p` is live-in to bb1 via `bb0 -> bb1` edge; bb1 overwrites `p` with a fresh `Boxed`
        // (and reads `p`? No, if `bb0` passes `p` to `bb1`, `bb1` uses `q = Boxed { ... }`
        // consuming `p` at its last use, OR `bb1` overwrites `p`).
        f.set_terminator(
            BlockId(0),
            Terminator::Branch {
                cond: Operand::Copy(Place::local(cond)),
                then_bb: bb1,
                else_bb: bb1,
            },
        );
        f.push_stmt(
            bb1,
            MirStmt::Assign(
                Place::local(q),
                Rvalue::Struct {
                    type_name: "Boxed".into(),
                    fields: vec![("label".into(), Operand::Move(Place::local(p)))],
                },
            ),
        );
        f.set_terminator(bb1, Terminator::Return(Operand::Move(Place::local(q))));
        let f_id = prog.alloc_fn(f);

        // Also verify `Enum` constructor reuse (`ResetReuse`) with `analyze_program_rc`.
        prog.enums
            .insert("Msg".into(), vec!["Empty".into(), "Text".into()]);
        let mut msg_payloads = BTreeMap::new();
        msg_payloads.insert("Text".into(), vec![Ty::Prim(PrimTy::String)]);
        prog.enum_payloads.insert("Msg".into(), msg_payloads);
        let msg_ty = Ty::Named {
            name: "Msg".into(),
            args: vec![],
        };

        let mut g = MirFn::new("reuse_enum", "m", msg_ty.clone(), dummy_span());
        let src_msg = g.alloc_local(Some("m1".into()), msg_ty.clone(), false, false);
        g.params.push(MirParam {
            local: src_msg,
            name: "m1".into(),
            mode: ParamMode::Take,
            ty: msg_ty.clone(),
        });
        let dst_msg = g.alloc_local(Some("m2".into()), msg_ty, false, false);
        g.push_stmt(
            BlockId(0),
            MirStmt::Assign(
                Place::local(dst_msg),
                Rvalue::Enum {
                    enum_name: "Msg".into(),
                    variant: "Text".into(),
                    fields: vec![Operand::Move(Place::local(src_msg))],
                },
            ),
        );
        g.set_terminator(
            BlockId(0),
            Terminator::Return(Operand::Move(Place::local(dst_msg))),
        );
        let g_id = prog.alloc_fn(g);

        let types = CTypeRegistry::from_program(&prog).expect("types");
        let plans = analyze_program_rc(&prog, &types);
        assert_eq!(
            plans[&f_id].blocks[&bb1].before_stmt.get(&0),
            Some(&vec![RcOp::ResetReuse { src: p, dst: q }])
        );
        assert_eq!(
            plans[&g_id].blocks[&BlockId(0)].before_stmt.get(&0),
            Some(&vec![RcOp::ResetReuse {
                src: src_msg,
                dst: dst_msg
            }])
        );
    }

    #[test]
    fn call_unwind_edge_does_not_drop_unwritten_dst() {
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
        // Suppose ok_bb uses `dst`, while fail_bb does NOT use `dst`.
        f.set_terminator(ok_bb, Terminator::Return(Operand::Move(Place::local(dst))));
        f.set_terminator(
            fail_bb,
            Terminator::Fail(Operand::Const(MirConst::Str("err".into()))),
        );

        let types = CTypeRegistry::new();
        let plan = analyze_fn_rc(&f, &types);
        let bb0 = &plan.blocks[&BlockId(0)];
        assert!(!bb0.edge_drops.contains_key(&fail_bb));
        assert!(!bb0.edge_drops.contains_key(&ok_bb));
    }
}

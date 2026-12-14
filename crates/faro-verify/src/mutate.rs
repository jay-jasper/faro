use crate::prop::VerifyConfig;
use faro_mir::{
    ContractMode, EvalOutcome, Interpreter, MirConst, MirFn, MirFnId, MirProgram, MirStmt, Operand,
    Place, Projection, RuntimeConfig, Rvalue, Terminator, Value,
};
use faro_syntax::ast::{BinaryOp, UnaryOp};
use faro_types::ty::{PrimTy, Ty};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;

/// Classification of a single MIR mutation operator applied to a function body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MutantKind {
    BinOpFlip,
    UnaryFlip,
    ConstPerturb,
    BranchInvert,
    DropStmt,
}

impl fmt::Display for MutantKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            MutantKind::BinOpFlip => "BinOpFlip",
            MutantKind::UnaryFlip => "UnaryFlip",
            MutantKind::ConstPerturb => "ConstPerturb",
            MutantKind::BranchInvert => "BranchInvert",
            MutantKind::DropStmt => "DropStmt",
        };
        f.write_str(name)
    }
}

/// Summary of one generated mutant and whether contracts or `@test`s killed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MutantSummary {
    pub id: usize,
    pub kind: MutantKind,
    pub block: usize,
    pub description: String,
    pub killed: bool,
    pub killed_by: Option<String>,
}

/// Aggregated mutation testing metrics and surviving mutants for a single function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MutationReport {
    pub total_mutants: usize,
    pub killed_mutants: usize,
    pub survived_mutants: usize,
    pub kill_rate_pct: u8,
    pub survivors: Vec<MutantSummary>,
}

#[derive(Debug, Clone)]
struct CandidateMutant {
    kind: MutantKind,
    block: usize,
    description: String,
    op: MutationOp,
}

#[derive(Debug, Clone)]
enum MutationOp {
    ReplaceStmt {
        bb_idx: usize,
        stmt_idx: usize,
        new_stmt: Box<MirStmt>,
    },
    SwapBranch {
        bb_idx: usize,
    },
}

fn eval_runtime_config(config: &VerifyConfig) -> RuntimeConfig {
    RuntimeConfig {
        contract_mode: ContractMode::All,
        max_steps: config.max_steps_per_call,
        clock_now: 1_000,
    }
}

fn flip_binary_op(op: BinaryOp) -> Option<BinaryOp> {
    match op {
        BinaryOp::Add => Some(BinaryOp::Sub),
        BinaryOp::Sub => Some(BinaryOp::Add),
        BinaryOp::Mul => Some(BinaryOp::Div),
        BinaryOp::Div => Some(BinaryOp::Mul),
        BinaryOp::Lt => Some(BinaryOp::Le),
        BinaryOp::Le => Some(BinaryOp::Lt),
        BinaryOp::Gt => Some(BinaryOp::Ge),
        BinaryOp::Ge => Some(BinaryOp::Gt),
        BinaryOp::Eq => Some(BinaryOp::Ne),
        BinaryOp::Ne => Some(BinaryOp::Eq),
        BinaryOp::And => Some(BinaryOp::Or),
        BinaryOp::Or => Some(BinaryOp::And),
        _ => None,
    }
}

fn binary_op_sym(op: BinaryOp) -> &'static str {
    match op {
        BinaryOp::Add => "+",
        BinaryOp::Sub => "-",
        BinaryOp::Mul => "*",
        BinaryOp::Div => "/",
        BinaryOp::Lt => "<",
        BinaryOp::Le => "<=",
        BinaryOp::Gt => ">",
        BinaryOp::Ge => ">=",
        BinaryOp::Eq => "==",
        BinaryOp::Ne => "!=",
        BinaryOp::And => "&&",
        BinaryOp::Or => "||",
        _ => "?",
    }
}

fn perturb_int(n: i128, ty: &Ty) -> Option<i128> {
    let (min, max): (i128, i128) = match ty {
        Ty::Prim(PrimTy::U8) => (0, u8::MAX as i128),
        Ty::Prim(PrimTy::U16) => (0, u16::MAX as i128),
        Ty::Prim(PrimTy::U32) => (0, u32::MAX as i128),
        Ty::Prim(PrimTy::U64) => (0, u64::MAX as i128),
        Ty::Prim(PrimTy::Usize) => (0, usize::MAX as i128),
        Ty::Prim(PrimTy::I8) => (i8::MIN as i128, i8::MAX as i128),
        Ty::Prim(PrimTy::I16) => (i16::MIN as i128, i16::MAX as i128),
        Ty::Prim(PrimTy::I32) => (i32::MIN as i128, i32::MAX as i128),
        Ty::Prim(PrimTy::I64) => (i64::MIN as i128, i64::MAX as i128),
        Ty::Prim(PrimTy::Isize) => (isize::MIN as i128, isize::MAX as i128),
        Ty::IntVar => (i64::MIN as i128, i64::MAX as i128),
        _ => return None,
    };
    let candidate = if n == 0 {
        1
    } else if n > 1 {
        n - 1
    } else {
        0
    };
    if candidate >= min && candidate <= max && candidate != n {
        Some(candidate)
    } else if 0 >= min && 0 <= max && n != 0 {
        Some(0)
    } else if 1 >= min && 1 <= max && n != 1 {
        Some(1)
    } else {
        None
    }
}

fn perturb_const(c: &MirConst) -> Option<MirConst> {
    match c {
        MirConst::Bool(b) => Some(MirConst::Bool(!b)),
        MirConst::Int(n, ty) => perturb_int(*n, ty).map(|m| MirConst::Int(m, ty.clone())),
        _ => None,
    }
}

fn collect_operand_locals(op: &Operand, out: &mut BTreeSet<usize>) {
    match op {
        Operand::Copy(p) | Operand::Move(p) => collect_place_locals(p, out),
        Operand::Const(_) => {}
    }
}

fn collect_place_locals(place: &Place, out: &mut BTreeSet<usize>) {
    out.insert(place.local.0);
    for proj in &place.projections {
        if let Projection::Index(idx_op) = proj {
            collect_operand_locals(idx_op, out);
        }
    }
}

fn collect_rvalue_locals(rval: &Rvalue, out: &mut BTreeSet<usize>) {
    match rval {
        Rvalue::Use(op)
        | Rvalue::Unary(_, op)
        | Rvalue::Len(op)
        | Rvalue::Discriminant(op)
        | Rvalue::ExtractField { base: op, .. }
        | Rvalue::MatchTest { scrutinee: op, .. }
        | Rvalue::WrapResult { value: op, .. } => collect_operand_locals(op, out),
        Rvalue::Binary(_, lhs, rhs)
        | Rvalue::ArrayRepeat {
            elem: lhs,
            count: rhs,
        } => {
            collect_operand_locals(lhs, out);
            collect_operand_locals(rhs, out);
        }
        Rvalue::Tuple(ops) | Rvalue::Array(ops) | Rvalue::Enum { fields: ops, .. } => {
            for op in ops {
                collect_operand_locals(op, out);
            }
        }
        Rvalue::Struct { fields, .. }
        | Rvalue::Closure {
            captures: fields, ..
        } => {
            for (_, op) in fields {
                collect_operand_locals(op, out);
            }
        }
        Rvalue::WrapOption(Some(op)) => collect_operand_locals(op, out),
        Rvalue::WrapOption(None)
        | Rvalue::ReadStatic(_)
        | Rvalue::ReadConst(_)
        | Rvalue::ReadOld(_) => {}
        Rvalue::PlaceRef { place, .. } => collect_place_locals(place, out),
    }
}

fn is_pure_spec_callee(callee: &faro_mir::MirCallee, args: &[faro_mir::MirArg]) -> bool {
    if args.iter().any(|a| a.inout_place.is_some()) {
        return false;
    }
    match callee {
        faro_mir::MirCallee::Builtin { target, method } => {
            if target.is_empty() {
                matches!(
                    method.as_str(),
                    "forall" | "exists" | "size_of" | "align_of"
                )
            } else {
                !matches!(
                    target.as_str(),
                    "Store" | "Atomic" | "ui" | "task" | "TaskScope" | "Volatile" | "extern"
                ) && !matches!(
                    method.as_str(),
                    "push" | "pop" | "insert" | "remove" | "clear" | "set" | "push_str" | "swap"
                )
            }
        }
        _ => false,
    }
}

fn terminator_successors(term: &Terminator) -> Vec<usize> {
    match term {
        Terminator::Goto(bb) => vec![bb.0],
        Terminator::Branch {
            then_bb, else_bb, ..
        } => {
            if then_bb == else_bb {
                vec![then_bb.0]
            } else {
                vec![then_bb.0, else_bb.0]
            }
        }
        Terminator::Call {
            next_bb,
            unwind_fail_bb,
            ..
        } => {
            let mut succs = vec![next_bb.0];
            if let Some(err_bb) = unwind_fail_bb {
                succs.push(err_bb.0);
            }
            succs
        }
        Terminator::Return(_)
        | Terminator::Fail(_)
        | Terminator::Trap { .. }
        | Terminator::Unreachable => Vec::new(),
    }
}

fn compute_post_dominators(func: &MirFn) -> (Vec<bool>, Vec<BTreeSet<usize>>) {
    let n = func.blocks.len();
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (bi, bb) in func.blocks.iter().enumerate() {
        for s in terminator_successors(&bb.terminator) {
            if s < n {
                preds[s].push(bi);
            }
        }
    }

    let mut can_reach_exit = vec![false; n];
    let mut queue = VecDeque::new();
    for (bi, bb) in func.blocks.iter().enumerate() {
        if matches!(bb.terminator, Terminator::Return(_) | Terminator::Fail(_)) {
            can_reach_exit[bi] = true;
            queue.push_back(bi);
        }
    }
    while let Some(cur) = queue.pop_front() {
        for &p in &preds[cur] {
            if !can_reach_exit[p] {
                can_reach_exit[p] = true;
                queue.push_back(p);
            }
        }
    }

    let all_exit_reaching: BTreeSet<usize> = (0..n).filter(|&b| can_reach_exit[b]).collect();
    let mut pdom: Vec<BTreeSet<usize>> = (0..n)
        .map(|b| {
            if !can_reach_exit[b] {
                BTreeSet::new()
            } else if matches!(
                func.blocks[b].terminator,
                Terminator::Return(_) | Terminator::Fail(_)
            ) {
                BTreeSet::from([b])
            } else {
                all_exit_reaching.clone()
            }
        })
        .collect();

    loop {
        let mut changed = false;
        for b in 0..n {
            if !can_reach_exit[b]
                || matches!(
                    func.blocks[b].terminator,
                    Terminator::Return(_) | Terminator::Fail(_)
                )
            {
                continue;
            }
            let succs: Vec<usize> = terminator_successors(&func.blocks[b].terminator)
                .into_iter()
                .filter(|&s| s < n && can_reach_exit[s])
                .collect();
            if succs.is_empty() {
                continue;
            }
            let mut next = pdom[succs[0]].clone();
            for &s in &succs[1..] {
                next.retain(|x| pdom[s].contains(x));
            }
            next.insert(b);
            if next != pdom[b] {
                pdom[b] = next;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    (can_reach_exit, pdom)
}

fn inner_bbs_has_cycle(func: &MirFn, inner_bbs: &BTreeSet<usize>) -> bool {
    // 0 = unvisited, 1 = visiting, 2 = done
    let mut state: BTreeMap<usize, u8> = BTreeMap::new();
    for &start in inner_bbs {
        if state.contains_key(&start) {
            continue;
        }
        let mut stack: Vec<(usize, usize)> = vec![(start, 0)];
        state.insert(start, 1);
        while let Some((node, next_idx)) = stack.pop() {
            let succs = terminator_successors(&func.blocks[node].terminator);
            if next_idx < succs.len() {
                stack.push((node, next_idx + 1));
                let s = succs[next_idx];
                if !inner_bbs.contains(&s) {
                    continue;
                }
                match state.get(&s).copied().unwrap_or(0) {
                    1 => return true,
                    0 => {
                        state.insert(s, 1);
                        stack.push((s, 0));
                    }
                    _ => {}
                }
            } else {
                state.insert(node, 2);
            }
        }
    }
    false
}

struct CandidateSpecBranch {
    inner_bbs: BTreeSet<usize>,
    written_locals: BTreeSet<usize>,
}

fn collect_candidate_spec_branches(
    func: &MirFn,
    param_locals: &BTreeSet<usize>,
) -> BTreeMap<usize, CandidateSpecBranch> {
    let (can_reach_exit, pdom) = compute_post_dominators(func);
    let mut candidates = BTreeMap::new();

    for (bb_idx, bb) in func.blocks.iter().enumerate() {
        let Terminator::Branch {
            then_bb, else_bb, ..
        } = &bb.terminator
        else {
            continue;
        };
        if then_bb == else_bb || !can_reach_exit[bb_idx] {
            continue;
        }

        let strict_pdom: Vec<usize> = pdom[bb_idx]
            .iter()
            .copied()
            .filter(|&b| b != bb_idx)
            .collect();
        let Some(join_bb) = strict_pdom
            .iter()
            .copied()
            .find(|&j| strict_pdom.iter().all(|k| pdom[j].contains(k)))
        else {
            continue;
        };

        let mut inner_bbs = BTreeSet::new();
        let mut queue = VecDeque::new();
        for start in [then_bb.0, else_bb.0] {
            if start != join_bb && inner_bbs.insert(start) {
                queue.push_back(start);
            }
        }

        let mut valid_diamond = !inner_bbs.is_empty();
        let mut written_locals = BTreeSet::new();

        while let Some(b) = queue.pop_front() {
            if b == bb_idx || b >= func.blocks.len() {
                valid_diamond = false;
                break;
            }
            let block = &func.blocks[b];
            for stmt in &block.stmts {
                match stmt {
                    MirStmt::Assign(place, _) => {
                        let is_unnamed_local = place.projections.is_empty()
                            && !param_locals.contains(&place.local.0)
                            && func
                                .locals
                                .get(place.local.0)
                                .is_some_and(|l| l.name.is_none());
                        if !is_unnamed_local {
                            valid_diamond = false;
                            break;
                        }
                        written_locals.insert(place.local.0);
                    }
                    MirStmt::Nop => {}
                    MirStmt::ContractCheck { .. }
                    | MirStmt::InvariantCheck { .. }
                    | MirStmt::WriteStatic { .. }
                    | MirStmt::PushCap { .. }
                    | MirStmt::PopCap
                    | MirStmt::DiscardUnique { .. } => {
                        valid_diamond = false;
                        break;
                    }
                }
            }
            if !valid_diamond {
                break;
            }

            match &block.terminator {
                Terminator::Goto(next) => {
                    if next.0 != join_bb && inner_bbs.insert(next.0) {
                        queue.push_back(next.0);
                    }
                }
                Terminator::Branch {
                    then_bb: t,
                    else_bb: e,
                    ..
                } => {
                    for next in [t.0, e.0] {
                        if next != join_bb && inner_bbs.insert(next) {
                            queue.push_back(next);
                        }
                    }
                }
                Terminator::Call {
                    callee,
                    args,
                    dst,
                    next_bb,
                    unwind_fail_bb: None,
                    ..
                } if is_pure_spec_callee(callee, args) => {
                    let is_unnamed_local = dst.projections.is_empty()
                        && !param_locals.contains(&dst.local.0)
                        && func
                            .locals
                            .get(dst.local.0)
                            .is_some_and(|l| l.name.is_none());
                    if !is_unnamed_local {
                        valid_diamond = false;
                        break;
                    }
                    written_locals.insert(dst.local.0);
                    if next_bb.0 != join_bb && inner_bbs.insert(next_bb.0) {
                        queue.push_back(next_bb.0);
                    }
                }
                Terminator::Trap { kind, .. } if kind == "MatchNonExhaustive" => {}
                Terminator::Call { .. }
                | Terminator::Return(_)
                | Terminator::Fail(_)
                | Terminator::Trap { .. }
                | Terminator::Unreachable => {
                    valid_diamond = false;
                    break;
                }
            }
        }

        if valid_diamond && !written_locals.is_empty() && !inner_bbs_has_cycle(func, &inner_bbs) {
            candidates.insert(
                bb_idx,
                CandidateSpecBranch {
                    inner_bbs,
                    written_locals,
                },
            );
        }
    }

    let mut cc_deps = BTreeSet::new();
    for bb in &func.blocks {
        for stmt in &bb.stmts {
            if let MirStmt::ContractCheck { cond, .. } = stmt {
                collect_operand_locals(cond, &mut cc_deps);
            }
        }
    }
    loop {
        let before = cc_deps.len();
        for bb in &func.blocks {
            for stmt in &bb.stmts {
                if let MirStmt::Assign(place, rval) = stmt {
                    if place.projections.is_empty()
                        && cc_deps.contains(&place.local.0)
                        && func
                            .locals
                            .get(place.local.0)
                            .is_some_and(|l| l.name.is_none())
                    {
                        collect_rvalue_locals(rval, &mut cc_deps);
                    }
                }
            }
            if let Terminator::Call {
                callee, args, dst, ..
            } = &bb.terminator
            {
                if is_pure_spec_callee(callee, args)
                    && dst.projections.is_empty()
                    && cc_deps.contains(&dst.local.0)
                    && func
                        .locals
                        .get(dst.local.0)
                        .is_some_and(|l| l.name.is_none())
                {
                    for arg in args {
                        collect_operand_locals(&arg.operand, &mut cc_deps);
                        if let Some(p) = &arg.inout_place {
                            collect_place_locals(p, &mut cc_deps);
                        }
                    }
                }
            }
        }
        for (&bb_idx, cand) in &candidates {
            if cand.written_locals.iter().any(|l| cc_deps.contains(l)) {
                if let Terminator::Branch { cond, .. } = &func.blocks[bb_idx].terminator {
                    collect_operand_locals(cond, &mut cc_deps);
                }
            }
        }
        if cc_deps.len() == before {
            break;
        }
    }

    candidates.retain(|_, cand| cand.written_locals.iter().any(|l| cc_deps.contains(l)));
    candidates
}

fn compute_keep_locals(func: &MirFn, spec_only_branches: &BTreeSet<usize>) -> BTreeSet<usize> {
    let mut keep = BTreeSet::new();
    for param in &func.params {
        keep.insert(param.local.0);
    }
    for (idx, local) in func.locals.iter().enumerate() {
        if local.name.is_some() {
            keep.insert(idx);
        }
    }
    for (bb_idx, bb) in func.blocks.iter().enumerate() {
        for stmt in &bb.stmts {
            match stmt {
                MirStmt::Assign(place, _) if !place.projections.is_empty() => {
                    collect_place_locals(place, &mut keep);
                }
                MirStmt::WriteStatic { value, .. } => collect_operand_locals(value, &mut keep),
                MirStmt::PushCap {
                    value, inout_place, ..
                } => {
                    collect_operand_locals(value, &mut keep);
                    if let Some(p) = inout_place {
                        collect_place_locals(p, &mut keep);
                    }
                }
                _ => {}
            }
        }
        match &bb.terminator {
            Terminator::Branch { cond, .. } => {
                if !spec_only_branches.contains(&bb_idx) {
                    collect_operand_locals(cond, &mut keep);
                }
            }
            Terminator::Return(op) | Terminator::Fail(op) => collect_operand_locals(op, &mut keep),
            Terminator::Call {
                callee, args, dst, ..
            } => {
                if !is_pure_spec_callee(callee, args) {
                    if let faro_mir::MirCallee::Indirect(op) = callee {
                        collect_operand_locals(op, &mut keep);
                    }
                    for arg in args {
                        collect_operand_locals(&arg.operand, &mut keep);
                        if let Some(p) = &arg.inout_place {
                            collect_place_locals(p, &mut keep);
                        }
                    }
                    collect_place_locals(dst, &mut keep);
                }
            }
            Terminator::Goto(_) | Terminator::Trap { .. } | Terminator::Unreachable => {}
        }
    }

    loop {
        let before = keep.len();
        for bb in &func.blocks {
            for stmt in &bb.stmts {
                if let MirStmt::Assign(place, rval) = stmt {
                    if !place.projections.is_empty() || keep.contains(&place.local.0) {
                        collect_place_locals(place, &mut keep);
                        collect_rvalue_locals(rval, &mut keep);
                    }
                }
            }
            if let Terminator::Call {
                callee, args, dst, ..
            } = &bb.terminator
            {
                if is_pure_spec_callee(callee, args)
                    && (!dst.projections.is_empty() || keep.contains(&dst.local.0))
                {
                    collect_place_locals(dst, &mut keep);
                    for arg in args {
                        collect_operand_locals(&arg.operand, &mut keep);
                        if let Some(p) = &arg.inout_place {
                            collect_place_locals(p, &mut keep);
                        }
                    }
                }
            }
        }
        if keep.len() == before {
            break;
        }
    }
    keep
}

/// Identifies locals that participate in real function semantics (vs temporaries used solely by
/// `ContractCheck`/`InvariantCheck`/`DiscardUnique`, which represent embedded spec checks) along
/// with spec-only branches inside `ContractCheck` expressions.
fn non_spec_analysis(func: &MirFn) -> (BTreeSet<usize>, BTreeSet<usize>) {
    let param_locals: BTreeSet<usize> = func.params.iter().map(|p| p.local.0).collect();
    let candidate_branches = collect_candidate_spec_branches(func, &param_locals);
    let mut spec_only_branches: BTreeSet<usize> = candidate_branches.keys().copied().collect();

    let keep = loop {
        let keep = compute_keep_locals(func, &spec_only_branches);
        let prev_spec = spec_only_branches.clone();
        spec_only_branches.retain(|bb_idx| {
            let Some(cand) = candidate_branches.get(bb_idx) else {
                return false;
            };
            if cand.written_locals.iter().any(|l| keep.contains(l)) {
                return false;
            }
            for &inner_bb in &cand.inner_bbs {
                if let Terminator::Branch {
                    then_bb, else_bb, ..
                } = &func.blocks[inner_bb].terminator
                {
                    if then_bb != else_bb && !prev_spec.contains(&inner_bb) {
                        return false;
                    }
                }
            }
            true
        });
        if spec_only_branches.len() == prev_spec.len() {
            break keep;
        }
    };

    (keep, spec_only_branches)
}

fn generate_candidates(func: &MirFn, max_mutants: usize) -> Vec<CandidateMutant> {
    if max_mutants == 0 {
        return Vec::new();
    }
    let (active_locals, spec_only_branches) = non_spec_analysis(func);
    let param_locals: BTreeSet<usize> = func.params.iter().map(|p| p.local.0).collect();
    let mut match_test_locals = BTreeSet::new();
    for bb in &func.blocks {
        for stmt in &bb.stmts {
            if let MirStmt::Assign(place, Rvalue::MatchTest { .. }) = stmt {
                if place.projections.is_empty() {
                    match_test_locals.insert(place.local.0);
                }
            }
        }
    }
    let mut seen_bare_non_param_init = BTreeSet::new();
    let mut out = Vec::new();

    for (bb_idx, bb) in func.blocks.iter().enumerate() {
        for (stmt_idx, stmt) in bb.stmts.iter().enumerate() {
            let MirStmt::Assign(place, rval) = stmt else {
                continue;
            };
            if place.projections.is_empty() && !active_locals.contains(&place.local.0) {
                continue;
            }

            match rval {
                Rvalue::Binary(op, lhs, rhs) => {
                    if let Some(flipped) = flip_binary_op(*op) {
                        out.push(CandidateMutant {
                            kind: MutantKind::BinOpFlip,
                            block: bb_idx,
                            description: format!(
                                "bb{bb_idx}#{stmt_idx}: `{}` -> `{}`",
                                binary_op_sym(*op),
                                binary_op_sym(flipped)
                            ),
                            op: MutationOp::ReplaceStmt {
                                bb_idx,
                                stmt_idx,
                                new_stmt: Box::new(MirStmt::Assign(
                                    place.clone(),
                                    Rvalue::Binary(flipped, lhs.clone(), rhs.clone()),
                                )),
                            },
                        });
                    }
                    if let Operand::Const(c) = lhs {
                        if let Some(pc) = perturb_const(c) {
                            out.push(CandidateMutant {
                                kind: MutantKind::ConstPerturb,
                                block: bb_idx,
                                description: format!(
                                    "bb{bb_idx}#{stmt_idx}: const `{c}` -> `{pc}`"
                                ),
                                op: MutationOp::ReplaceStmt {
                                    bb_idx,
                                    stmt_idx,
                                    new_stmt: Box::new(MirStmt::Assign(
                                        place.clone(),
                                        Rvalue::Binary(*op, Operand::Const(pc), rhs.clone()),
                                    )),
                                },
                            });
                        }
                    }
                    if let Operand::Const(c) = rhs {
                        if let Some(pc) = perturb_const(c) {
                            out.push(CandidateMutant {
                                kind: MutantKind::ConstPerturb,
                                block: bb_idx,
                                description: format!(
                                    "bb{bb_idx}#{stmt_idx}: const `{c}` -> `{pc}`"
                                ),
                                op: MutationOp::ReplaceStmt {
                                    bb_idx,
                                    stmt_idx,
                                    new_stmt: Box::new(MirStmt::Assign(
                                        place.clone(),
                                        Rvalue::Binary(*op, lhs.clone(), Operand::Const(pc)),
                                    )),
                                },
                            });
                        }
                    }
                }
                Rvalue::Unary(uop @ (UnaryOp::Not | UnaryOp::Neg), inner) => {
                    let sym = match uop {
                        UnaryOp::Not => "!",
                        UnaryOp::Neg => "-",
                    };
                    out.push(CandidateMutant {
                        kind: MutantKind::UnaryFlip,
                        block: bb_idx,
                        description: format!("bb{bb_idx}#{stmt_idx}: drop unary `{sym}`"),
                        op: MutationOp::ReplaceStmt {
                            bb_idx,
                            stmt_idx,
                            new_stmt: Box::new(MirStmt::Assign(
                                place.clone(),
                                Rvalue::Use(inner.clone()),
                            )),
                        },
                    });
                }
                Rvalue::Use(Operand::Const(c)) => {
                    if let Some(pc) = perturb_const(c) {
                        out.push(CandidateMutant {
                            kind: MutantKind::ConstPerturb,
                            block: bb_idx,
                            description: format!("bb{bb_idx}#{stmt_idx}: const `{c}` -> `{pc}`"),
                            op: MutationOp::ReplaceStmt {
                                bb_idx,
                                stmt_idx,
                                new_stmt: Box::new(MirStmt::Assign(
                                    place.clone(),
                                    Rvalue::Use(Operand::Const(pc)),
                                )),
                            },
                        });
                    }
                }
                _ => {}
            }

            let is_named_mut = func
                .locals
                .get(place.local.0)
                .is_some_and(|l| l.name.is_some() && l.is_mut);
            let allow_drop = if !place.projections.is_empty() {
                true
            } else if is_named_mut {
                if param_locals.contains(&place.local.0) {
                    true
                } else {
                    !seen_bare_non_param_init.insert(place.local.0)
                }
            } else {
                false
            };
            if allow_drop {
                out.push(CandidateMutant {
                    kind: MutantKind::DropStmt,
                    block: bb_idx,
                    description: format!("bb{bb_idx}#{stmt_idx}: drop assignment to `{place}`"),
                    op: MutationOp::ReplaceStmt {
                        bb_idx,
                        stmt_idx,
                        new_stmt: Box::new(MirStmt::Nop),
                    },
                });
            }
        }

        if let Terminator::Branch {
            cond,
            then_bb,
            else_bb,
        } = &bb.terminator
        {
            let is_match_branch = match cond {
                Operand::Copy(p) | Operand::Move(p) => {
                    p.projections.is_empty() && match_test_locals.contains(&p.local.0)
                }
                Operand::Const(_) => false,
            };
            if then_bb != else_bb && !is_match_branch && !spec_only_branches.contains(&bb_idx) {
                out.push(CandidateMutant {
                    kind: MutantKind::BranchInvert,
                    block: bb_idx,
                    description: format!("bb{bb_idx}: invert branch `{then_bb}` <-> `{else_bb}`"),
                    op: MutationOp::SwapBranch { bb_idx },
                });
            }
        }
    }

    out.truncate(max_mutants);
    out
}

fn apply_mutation(program: &mut MirProgram, fn_id: MirFnId, op: &MutationOp) {
    let Some(func) = program.get_fn_mut(fn_id) else {
        return;
    };
    match op {
        MutationOp::ReplaceStmt {
            bb_idx,
            stmt_idx,
            new_stmt,
        } => {
            if let Some(bb) = func.blocks.get_mut(*bb_idx) {
                if let Some(slot) = bb.stmts.get_mut(*stmt_idx) {
                    *slot = (**new_stmt).clone();
                }
            }
        }
        MutationOp::SwapBranch { bb_idx } => {
            if let Some(bb) = func.blocks.get_mut(*bb_idx) {
                if let Terminator::Branch {
                    then_bb, else_bb, ..
                } = &mut bb.terminator
                {
                    std::mem::swap(then_bb, else_bb);
                }
            }
        }
    }
}

pub(crate) fn baseline_passing_tests(
    program: &MirProgram,
    config: &VerifyConfig,
) -> Vec<(MirFnId, String)> {
    let mut passing = Vec::new();
    for &test_id in &program.tests {
        let Some(test_fn) = program.get_fn(test_id) else {
            continue;
        };
        let mut interp = Interpreter::new(program.clone(), eval_runtime_config(config));
        if matches!(
            interp.call_fn_id(test_id, Vec::new()),
            Ok(EvalOutcome::Return(_))
        ) {
            passing.push((test_id, test_fn.name.clone()));
        }
    }
    passing
}

/// Generates and evaluates deterministic MIR mutants for `fn_id`, returning the mutation kill-rate report.
pub fn run_mutation_tests(
    program: &MirProgram,
    fn_id: MirFnId,
    witnesses: &[Vec<Value>],
    config: &VerifyConfig,
) -> MutationReport {
    let Some(func) = program.get_fn(fn_id) else {
        return MutationReport {
            total_mutants: 0,
            killed_mutants: 0,
            survived_mutants: 0,
            kill_rate_pct: 100,
            survivors: Vec::new(),
        };
    };

    let candidates = generate_candidates(func, config.max_mutants);
    let total_mutants = candidates.len();
    if total_mutants == 0 {
        return MutationReport {
            total_mutants: 0,
            killed_mutants: 0,
            survived_mutants: 0,
            kill_rate_pct: 100,
            survivors: Vec::new(),
        };
    }

    let passing_tests = baseline_passing_tests(program, config);
    let mut killed_mutants = 0usize;
    let mut survivors = Vec::new();

    for (id, cand) in candidates.into_iter().enumerate() {
        let mut mutated = program.clone();
        apply_mutation(&mut mutated, fn_id, &cand.op);

        let mut killed_by: Option<String> = None;
        for args in witnesses {
            let mut interp = Interpreter::new(mutated.clone(), eval_runtime_config(config));
            if let Err(trap) = interp.call_fn_id(fn_id, args.clone()) {
                killed_by = Some(format!("contract ({:?})", trap.kind));
                break;
            }
        }

        if killed_by.is_none() {
            for (test_id, test_name) in &passing_tests {
                let mut interp = Interpreter::new(mutated.clone(), eval_runtime_config(config));
                match interp.call_fn_id(*test_id, Vec::new()) {
                    Ok(EvalOutcome::Return(_)) => {}
                    Ok(EvalOutcome::Fail(_)) | Err(_) => {
                        killed_by = Some(format!("@test {test_name}"));
                        break;
                    }
                }
            }
        }

        if killed_by.is_some() {
            killed_mutants += 1;
        } else {
            survivors.push(MutantSummary {
                id,
                kind: cand.kind,
                block: cand.block,
                description: cand.description,
                killed: false,
                killed_by: None,
            });
        }
    }

    let survived_mutants = total_mutants - killed_mutants;
    let kill_rate_pct = ((killed_mutants * 100) / total_mutants) as u8;

    MutationReport {
        total_mutants,
        killed_mutants,
        survived_mutants,
        kill_rate_pct,
        survivors,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prop::run_property_tests;
    use faro_check::{check_workspace_detailed, SourceFile};
    use faro_mir::lower_workspace;

    fn compile_src(name: &str, src: &str) -> MirProgram {
        let checked = check_workspace_detailed(&[SourceFile {
            name: name.to_string(),
            content: src.to_string(),
        }]);
        assert!(
            checked.diagnostics.is_empty(),
            "diagnostics: {:#?}",
            checked.diagnostics
        );
        lower_workspace(&checked).expect("lowering")
    }

    #[test]
    fn generates_all_five_mutant_kinds_without_touching_contracts_or_match_test() {
        let prog = compile_src(
            "all_kinds.faro",
            r#"
pub enum Flag { On, Off }
pub fn demo(flag: Flag, cond: bool, x_in: i32) -> i32
contract {
    ensure result >= -1000
} {
    let mut x = x_in
    let neg = -x
    let inv = !cond
    if inv {
        let y = neg + 1
        match flag {
            Flag.On => return y,
            Flag.Off => return 0,
        }
    }
    x = x + 2
    return x
}
"#,
        );
        let fn_id = prog.lookup_fn("all_kinds.faro", "demo").unwrap();
        let func = prog.get_fn(fn_id).unwrap();
        let orig_requires = func.requires.clone();
        let orig_ensures = func.ensures.clone();
        let orig_onfails = func.onfails.clone();
        let orig_old = func.old_captures.clone();

        let candidates = generate_candidates(func, 64);
        assert!(candidates.iter().any(|c| c.kind == MutantKind::BinOpFlip));
        assert!(candidates.iter().any(|c| c.kind == MutantKind::UnaryFlip));
        assert!(candidates
            .iter()
            .any(|c| c.kind == MutantKind::ConstPerturb));
        assert!(candidates
            .iter()
            .any(|c| c.kind == MutantKind::BranchInvert));
        assert!(candidates.iter().any(|c| c.kind == MutantKind::DropStmt));

        // Ensure no mutant touches ContractCheck/InvariantCheck/MatchTest statements.
        for c in &candidates {
            let mut mutated = prog.clone();
            apply_mutation(&mut mutated, fn_id, &c.op);
            let mfn = mutated.get_fn(fn_id).unwrap();
            assert_eq!(mfn.requires, orig_requires);
            assert_eq!(mfn.ensures, orig_ensures);
            assert_eq!(mfn.onfails, orig_onfails);
            assert_eq!(mfn.old_captures, orig_old);
        }
    }

    #[test]
    fn preserves_contract_invariant_cap_and_discard_stmts_and_respects_max_mutants() {
        let prog = compile_src(
            "preserve_spec_stmts.faro",
            r#"
pub cap Log {
    fn log(self, v: u32)
}
pub struct NoopLog {}
impl Log for NoopLog {
    fn log(self, v: u32) {}
}
pub unique struct Token {
    pub val: u32,
    invariant val > 0
}
impl Token {
    pub fn discard(take self) {}
}

pub fn count_up(n: u32) -> u32
contract {
    require n <= 20
    ensure result == n
} {
    let logger = NoopLog()
    let tok = Token(val: 1)
    let mut i: u32 = 0
    with { Log: logger } {
        while i < n
            invariant i <= n
            decreases n - i
        {
            Log.log(i)
            i = i + 1
        }
    }
    tok.discard()
    return i
}
"#,
        );
        let fn_id = prog
            .lookup_fn("preserve_spec_stmts.faro", "count_up")
            .unwrap();
        let func = prog.get_fn(fn_id).unwrap();

        let is_protected = |s: &MirStmt| {
            matches!(
                s,
                MirStmt::ContractCheck { .. }
                    | MirStmt::InvariantCheck { .. }
                    | MirStmt::PushCap { .. }
                    | MirStmt::PopCap
                    | MirStmt::DiscardUnique { .. }
            )
        };
        let orig_protected: Vec<(usize, usize, MirStmt)> = func
            .blocks
            .iter()
            .enumerate()
            .flat_map(|(bi, bb)| {
                bb.stmts
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| is_protected(s))
                    .map(move |(si, s)| (bi, si, s.clone()))
            })
            .collect();
        assert!(!orig_protected.is_empty());

        let candidates = generate_candidates(func, 64);
        assert!(!candidates.is_empty());
        for c in &candidates {
            let mut mutated = prog.clone();
            apply_mutation(&mut mutated, fn_id, &c.op);
            let mfn = mutated.get_fn(fn_id).unwrap();
            let mut_protected: Vec<(usize, usize, MirStmt)> = mfn
                .blocks
                .iter()
                .enumerate()
                .flat_map(|(bi, bb)| {
                    bb.stmts
                        .iter()
                        .enumerate()
                        .filter(|(_, s)| is_protected(s))
                        .map(move |(si, s)| (bi, si, s.clone()))
                })
                .collect();
            assert_eq!(mut_protected, orig_protected);
        }

        let cfg = VerifyConfig {
            max_mutants: 3,
            ..VerifyConfig::default()
        };
        let (_, witnesses) = run_property_tests(&prog, fn_id, &cfg);
        let report = run_mutation_tests(&prog, fn_id, &witnesses, &cfg);
        assert!(report.total_mutants <= 3);
    }

    #[test]
    fn strong_contract_kills_mutants_while_weak_contract_leaves_survivors() {
        let prog = compile_src(
            "kill_vs_survive.faro",
            r#"
pub fn inc_strong(x: u32) -> u32
contract {
    require x < 1000
    ensure result == x + 1
} {
    return x + 1
}

pub fn add_weak(a: i64, b: i64) -> i64
contract {
    require a >= -100 && a <= 100 && b >= -100 && b <= 100
    ensure result >= -1000
} {
    return a + b
}
"#,
        );
        let cfg = VerifyConfig::default();

        let strong_id = prog
            .lookup_fn("kill_vs_survive.faro", "inc_strong")
            .unwrap();
        let (s_prop, s_w) = run_property_tests(&prog, strong_id, &cfg);
        assert!(s_prop.passed);
        let s_mut = run_mutation_tests(&prog, strong_id, &s_w, &cfg);
        assert!(s_mut.total_mutants > 0);
        assert_eq!(s_mut.kill_rate_pct, 100);
        assert!(s_mut.survivors.is_empty());

        let weak_id = prog.lookup_fn("kill_vs_survive.faro", "add_weak").unwrap();
        let (w_prop, w_w) = run_property_tests(&prog, weak_id, &cfg);
        assert!(w_prop.passed);
        let w_mut = run_mutation_tests(&prog, weak_id, &w_w, &cfg);
        assert!(w_mut.total_mutants > 0);
        assert_eq!(w_mut.kill_rate_pct, 0);
        assert!(!w_mut.survivors.is_empty());
    }

    #[test]
    fn passing_at_test_kills_mutant_when_contract_alone_would_not() {
        let prog = compile_src(
            "test_kills.faro",
            r#"
pub fn double_weak(x: u64) -> u64
contract {
    require x < 1000
    ensure result >= x
} {
    return x + x
}

@test
fn test_double_weak() {
    assert(double_weak(3) == 6)
}
"#,
        );
        let cfg = VerifyConfig::default();
        let fn_id = prog.lookup_fn("test_kills.faro", "double_weak").unwrap();
        let (_, witnesses) = run_property_tests(&prog, fn_id, &cfg);
        let report = run_mutation_tests(&prog, fn_id, &witnesses, &cfg);
        assert!(report.total_mutants > 0);
        assert_eq!(report.kill_rate_pct, 100);
        assert!(report.survivors.is_empty());
    }

    #[test]
    fn never_mutates_loop_invariant_forall_or_short_circuit_spec_branches() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(|p| p.parent())
            .expect("workspace root");
        let find_src =
            std::fs::read_to_string(root.join("spec/examples/valid/09_verify_find.faro"))
                .expect("read 09_verify_find.faro");
        let find_prog = compile_src("09_verify_find.faro", &find_src);
        let find_id = find_prog.lookup_fn("09_verify_find.faro", "find").unwrap();
        let find_fn = find_prog.get_fn(find_id).unwrap();

        let candidates = generate_candidates(find_fn, 64);
        assert!(!candidates.is_empty());

        // Find all locals feeding `invariant forall(0..i, ...)` via Binary(Range, ...).
        let (active_locals, _) = non_spec_analysis(find_fn);
        for (bi, bb) in find_fn.blocks.iter().enumerate() {
            for (si, stmt) in bb.stmts.iter().enumerate() {
                if let MirStmt::Assign(place, Rvalue::Binary(BinaryOp::Range, _, _)) = stmt {
                    assert!(
                        !active_locals.contains(&place.local.0),
                        "0..i Range in invariant should not be marked non-spec (bb{bi}#{si})"
                    );
                    assert!(
                        !candidates.iter().any(|c| matches!(
                            &c.op,
                            MutationOp::ReplaceStmt { bb_idx, stmt_idx, .. }
                                if *bb_idx == bi && *stmt_idx == si
                        )),
                        "must not mutate 0..i inside invariant forall (bb{bi}#{si})"
                    );
                }
            }
        }

        let cfg = VerifyConfig::default();
        let (prop_res, witnesses) = run_property_tests(&find_prog, find_id, &cfg);
        assert!(prop_res.passed);
        let mut_report = run_mutation_tests(&find_prog, find_id, &witnesses, &cfg);
        assert!(
            mut_report.kill_rate_pct >= 80,
            "expected kill_rate_pct >= 80 on 09_verify_find.faro, got {mut_report:#?}"
        );

        // Short-circuit `&&` / `||` inside `invariant` must not be seeded or branch-inverted.
        let sc_prog = compile_src(
            "short_circuit_inv.faro",
            r#"
pub fn sum_prefix(xs: Slice<u32>, limit: usize) -> u32
contract {
    require limit <= xs.len()
    ensure result >= 0
} {
    let mut i: usize = 0
    let mut acc: u32 = 0
    while i < limit
        invariant i <= limit && (i <= xs.len() || i == 0) && forall(0..i, |j| xs[j] >= 0)
        decreases limit - i
    {
        acc = acc + xs[i]
        i = i + 1
    }
    return acc
}
"#,
        );
        let sc_id = sc_prog
            .lookup_fn("short_circuit_inv.faro", "sum_prefix")
            .unwrap();
        let sc_fn = sc_prog.get_fn(sc_id).unwrap();
        let (sc_active, sc_spec_branches) = non_spec_analysis(sc_fn);
        assert!(
            !sc_spec_branches.is_empty(),
            "expected short-circuit branches in invariant to be classified as spec-only"
        );
        for (bi, bb) in sc_fn.blocks.iter().enumerate() {
            for (si, stmt) in bb.stmts.iter().enumerate() {
                if let MirStmt::Assign(place, Rvalue::Binary(BinaryOp::Range, _, _)) = stmt {
                    assert!(
                        !sc_active.contains(&place.local.0),
                        "0..i inside short-circuit invariant must not be active (bb{bi}#{si})"
                    );
                }
            }
        }
        let sc_candidates = generate_candidates(sc_fn, 64);
        for c in &sc_candidates {
            if let MutationOp::SwapBranch { bb_idx } = c.op {
                assert!(
                    !sc_spec_branches.contains(&bb_idx),
                    "must not BranchInvert spec-only branch bb{bb_idx}"
                );
            }
        }
        // Only the loop `while i < limit` branch should have BranchInvert.
        let branch_inv_count = sc_candidates
            .iter()
            .filter(|c| c.kind == MutantKind::BranchInvert)
            .count();
        assert_eq!(branch_inv_count, 1);
    }

    #[test]
    fn trivial_ensure_true_with_let_mut_and_match_has_zero_false_positive_kills() {
        let prog = compile_src(
            "mut_match_trivial.faro",
            r#"
pub enum OptVal {
    Num(i32),
    Empty,
}

pub struct Boxed {
    pub v: i32,
}

pub fn with_mut_and_match(inout b: Boxed, opt: OptVal) -> i32
contract {
    ensure true
} {
    let mut acc: i32 = 10
    acc = acc + 2
    b.v = b.v + 1
    match opt {
        OptVal.Num(n) => return acc + n,
        OptVal.Empty => return acc,
    }
}
"#,
        );
        let cfg = VerifyConfig::default();
        let fn_id = prog
            .lookup_fn("mut_match_trivial.faro", "with_mut_and_match")
            .unwrap();
        let func = prog.get_fn(fn_id).unwrap();
        let candidates = generate_candidates(func, 64);

        // No BranchInvert on MatchTest branches.
        assert!(
            !candidates
                .iter()
                .any(|c| c.kind == MutantKind::BranchInvert),
            "MatchTest branch must not get BranchInvert: {candidates:#?}"
        );

        // DropStmt should exist for `acc = acc + 2` and `b.v = b.v + 1`, but NOT for `let mut acc = 10`.
        let drop_mutants: Vec<&CandidateMutant> = candidates
            .iter()
            .filter(|c| c.kind == MutantKind::DropStmt)
            .collect();
        assert_eq!(
            drop_mutants.len(),
            2,
            "expected DropStmt only for reassignment and field write: {drop_mutants:#?}"
        );

        let (prop_res, witnesses) = run_property_tests(&prog, fn_id, &cfg);
        assert!(prop_res.passed);
        let mut_report = run_mutation_tests(&prog, fn_id, &witnesses, &cfg);
        assert!(mut_report.total_mutants > 0);
        assert_eq!(
            mut_report.kill_rate_pct, 0,
            "expected 0% false-positive kill rate under `ensure true`, got {mut_report:#?}"
        );
    }

    #[test]
    fn eval_runtime_config_uses_full_max_steps_per_call() {
        let cfg = VerifyConfig {
            max_steps_per_call: 25_000,
            ..VerifyConfig::default()
        };
        assert_eq!(eval_runtime_config(&cfg).max_steps, 25_000);
    }
}

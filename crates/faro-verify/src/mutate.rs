use crate::prop::VerifyConfig;
use faro_mir::{
    ContractMode, EvalOutcome, Interpreter, MirConst, MirFn, MirFnId, MirProgram, MirStmt, Operand,
    Place, Projection, RuntimeConfig, Rvalue, Terminator, Value,
};
use faro_syntax::ast::{BinaryOp, UnaryOp};
use faro_types::ty::{PrimTy, Ty};
use std::collections::BTreeSet;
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
        max_steps: config.max_steps_per_call.min(10_000),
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

/// Identifies locals that participate in real function semantics (vs temporaries used solely by
/// `ContractCheck`/`InvariantCheck`/`DiscardUnique`, which represent embedded spec checks).
fn non_spec_locals(func: &MirFn) -> BTreeSet<usize> {
    let mut keep = BTreeSet::new();
    for param in &func.params {
        keep.insert(param.local.0);
    }
    for (idx, local) in func.locals.iter().enumerate() {
        if local.name.is_some() {
            keep.insert(idx);
        }
    }
    for bb in &func.blocks {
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
            Terminator::Branch { cond, .. } => collect_operand_locals(cond, &mut keep),
            Terminator::Return(op) | Terminator::Fail(op) => collect_operand_locals(op, &mut keep),
            Terminator::Call {
                callee, args, dst, ..
            } => {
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
        }
        if keep.len() == before {
            break;
        }
    }
    keep
}

fn generate_candidates(func: &MirFn, max_mutants: usize) -> Vec<CandidateMutant> {
    if max_mutants == 0 {
        return Vec::new();
    }
    let active_locals = non_spec_locals(func);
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
            if !place.projections.is_empty() || is_named_mut {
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
            then_bb, else_bb, ..
        } = &bb.terminator
        {
            if then_bb != else_bb {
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

fn baseline_passing_tests(program: &MirProgram, config: &VerifyConfig) -> Vec<(MirFnId, String)> {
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
}

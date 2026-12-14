use crate::gen::{generate_args, is_generatable_ty, Rng};
use faro_mir::{
    ContractMode, EvalOutcome, Interpreter, MirFn, MirFnId, MirProgram, RuntimeConfig, Trap,
    TrapKind, Value,
};
use std::time::Instant;

/// Configuration for property-based contract and mutation verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyConfig {
    pub seed: u64,
    pub cases_per_fn: usize,
    pub max_attempts_factor: usize,
    pub max_steps_per_call: usize,
    pub max_mutants: usize,
}

impl Default for VerifyConfig {
    fn default() -> Self {
        Self {
            seed: 0x5EED_FA40_u64,
            cases_per_fn: 48,
            max_attempts_factor: 12,
            max_steps_per_call: 50_000,
            max_mutants: 64,
        }
    }
}

/// Concrete failing input and trap diagnostic captured when a property check fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Counterexample {
    pub args: Vec<String>,
    pub trap_kind: String,
    pub message: String,
}

/// Summary of property-based contract testing for a single MIR function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PropertyTestResult {
    pub fn_name: String,
    pub owner: Option<String>,
    pub module: String,
    pub passed: bool,
    pub skipped_reason: Option<String>,
    pub cases_run: usize,
    pub passed_cases: usize,
    pub fail_cases: usize,
    pub discarded_inputs: usize,
    pub counterexample: Option<Counterexample>,
    pub elapsed_ms: u64,
}

fn runtime_config(config: &VerifyConfig) -> RuntimeConfig {
    RuntimeConfig {
        contract_mode: ContractMode::All,
        max_steps: config.max_steps_per_call,
        clock_now: 1_000,
    }
}

fn check_value_invariants(val: &Value, program: &MirProgram, config: &VerifyConfig) -> bool {
    match val {
        Value::Struct { type_name, fields } => {
            if !fields
                .values()
                .all(|fv| check_value_invariants(fv, program, config))
            {
                return false;
            }
            if let Some(sdef) = program.structs.get(type_name) {
                for inv in &sdef.invariants {
                    let mut interp = Interpreter::new(program.clone(), runtime_config(config));
                    match interp.call_fn_id(inv.eval_fn, vec![val.clone()]) {
                        Ok(EvalOutcome::Return(Value::Bool(true))) => {}
                        _ => return false,
                    }
                }
            }
            true
        }
        Value::Tuple(elems)
        | Value::Array(elems)
        | Value::Vec(elems)
        | Value::Slice { elems, .. }
        | Value::Enum { fields: elems, .. } => elems
            .iter()
            .all(|elem| check_value_invariants(elem, program, config)),
        Value::Option(Some(inner))
        | Value::Shared(inner)
        | Value::Result(Ok(inner))
        | Value::Result(Err(inner)) => check_value_invariants(inner, program, config),
        Value::Map(entries) => entries.iter().all(|(k, v)| {
            check_value_invariants(k, program, config) && check_value_invariants(v, program, config)
        }),
        _ => true,
    }
}

fn check_requires(
    func: &MirFn,
    args: &[Value],
    program: &MirProgram,
    config: &VerifyConfig,
) -> Result<bool, Trap> {
    for req in &func.requires {
        let mut interp = Interpreter::new(program.clone(), runtime_config(config));
        match interp.call_fn_id(req.eval_fn, args.to_vec()) {
            Ok(EvalOutcome::Return(Value::Bool(true))) => {}
            Err(trap) if trap.kind == TrapKind::UnboundCapability => return Err(trap),
            Ok(_) | Err(_) => return Ok(false),
        }
    }
    Ok(true)
}

/// Runs deterministic property-based contract tests against `fn_id`, returning the summary and witness inputs.
pub fn run_property_tests(
    program: &MirProgram,
    fn_id: MirFnId,
    config: &VerifyConfig,
) -> (PropertyTestResult, Vec<Vec<Value>>) {
    let (res, witnesses, _) = run_property_tests_detailed(program, fn_id, config);
    (res, witnesses)
}

pub(crate) fn run_property_tests_detailed(
    program: &MirProgram,
    fn_id: MirFnId,
    config: &VerifyConfig,
) -> (PropertyTestResult, Vec<Vec<Value>>, bool) {
    let start = Instant::now();
    let Some(func) = program.get_fn(fn_id) else {
        return (
            PropertyTestResult {
                fn_name: format!("{fn_id}"),
                owner: None,
                module: String::new(),
                passed: false,
                skipped_reason: Some(format!("missing function {fn_id}")),
                cases_run: 0,
                passed_cases: 0,
                fail_cases: 0,
                discarded_inputs: 0,
                counterexample: None,
                elapsed_ms: start.elapsed().as_millis() as u64,
            },
            Vec::new(),
            false,
        );
    };

    let fn_name = func.name.clone();
    let owner = func.owner.clone();
    let module = func.module_id.clone();

    if !func
        .params
        .iter()
        .all(|p| is_generatable_ty(&p.ty, program))
    {
        return (
            PropertyTestResult {
                fn_name,
                owner,
                module,
                passed: true,
                skipped_reason: Some("function has non-generatable parameter type".to_string()),
                cases_run: 0,
                passed_cases: 0,
                fail_cases: 0,
                discarded_inputs: 0,
                counterexample: None,
                elapsed_ms: start.elapsed().as_millis() as u64,
            },
            Vec::new(),
            false,
        );
    }

    let mut rng = Rng::new(config.seed);
    let mut witnesses = Vec::new();
    let mut cases_run = 0usize;
    let mut passed_cases = 0usize;
    let mut fail_cases = 0usize;
    let mut discarded_inputs = 0usize;

    let target_cases = if func.params.is_empty() {
        config.cases_per_fn.min(1)
    } else {
        config.cases_per_fn
    };
    let max_attempts = if func.params.is_empty() {
        target_cases
    } else {
        target_cases
            .saturating_mul(config.max_attempts_factor)
            .max(target_cases)
    };

    let mut attempt = 0usize;
    let mut invariant_retries = 0usize;
    let max_invariant_retries = if func.params.is_empty() {
        0
    } else {
        max_attempts.saturating_mul(24)
    };
    while attempt < max_attempts {
        if cases_run >= target_cases {
            break;
        }
        let boundary_bias = (attempt + invariant_retries).is_multiple_of(2);
        let Some(args) = generate_args(func, program, &mut rng, boundary_bias) else {
            discarded_inputs += 1;
            attempt += 1;
            continue;
        };

        if !args
            .iter()
            .all(|arg| check_value_invariants(arg, program, config))
        {
            discarded_inputs += 1;
            if invariant_retries < max_invariant_retries {
                invariant_retries += 1;
            } else {
                attempt += 1;
            }
            continue;
        }
        attempt += 1;

        match check_requires(func, &args, program, config) {
            Ok(true) => {}
            Ok(false) => {
                discarded_inputs += 1;
                continue;
            }
            Err(trap) => {
                let is_unbound = trap.kind == TrapKind::UnboundCapability;
                return (
                    PropertyTestResult {
                        fn_name,
                        owner,
                        module,
                        passed: true,
                        skipped_reason: Some(trap.message),
                        cases_run,
                        passed_cases,
                        fail_cases,
                        discarded_inputs,
                        counterexample: None,
                        elapsed_ms: start.elapsed().as_millis() as u64,
                    },
                    witnesses,
                    is_unbound,
                );
            }
        }

        let mut interp = Interpreter::new(program.clone(), runtime_config(config));
        match interp.call_fn_id(fn_id, args.clone()) {
            Ok(EvalOutcome::Return(_)) => {
                cases_run += 1;
                passed_cases += 1;
                witnesses.push(args);
            }
            Ok(EvalOutcome::Fail(_)) => {
                cases_run += 1;
                fail_cases += 1;
                witnesses.push(args);
            }
            Err(trap) if trap.kind == TrapKind::UnboundCapability => {
                return (
                    PropertyTestResult {
                        fn_name,
                        owner,
                        module,
                        passed: true,
                        skipped_reason: Some(trap.message),
                        cases_run,
                        passed_cases,
                        fail_cases,
                        discarded_inputs,
                        counterexample: None,
                        elapsed_ms: start.elapsed().as_millis() as u64,
                    },
                    witnesses,
                    true,
                );
            }
            Err(trap) => {
                cases_run += 1;
                return (
                    PropertyTestResult {
                        fn_name,
                        owner,
                        module,
                        passed: false,
                        skipped_reason: None,
                        cases_run,
                        passed_cases,
                        fail_cases,
                        discarded_inputs,
                        counterexample: Some(Counterexample {
                            args: args.iter().map(ToString::to_string).collect(),
                            trap_kind: trap.kind.as_str().to_string(),
                            message: trap.message,
                        }),
                        elapsed_ms: start.elapsed().as_millis() as u64,
                    },
                    witnesses,
                    false,
                );
            }
        }
    }

    let skipped_reason = if cases_run == 0 {
        Some("could not generate inputs satisfying preconditions".to_string())
    } else {
        None
    };

    (
        PropertyTestResult {
            fn_name,
            owner,
            module,
            passed: true,
            skipped_reason,
            cases_run,
            passed_cases,
            fail_cases,
            discarded_inputs,
            counterexample: None,
            elapsed_ms: start.elapsed().as_millis() as u64,
        },
        witnesses,
        false,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use faro_check::{check_workspace_detailed, SourceFile};
    use faro_mir::lower_workspace;
    use std::fs;
    use std::path::{Path, PathBuf};

    fn compile_src(name: &str, src: &str) -> MirProgram {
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

    fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(|p| p.parent())
            .expect("workspace root")
            .to_path_buf()
    }

    fn compile_spec_example(rel_path: &str) -> MirProgram {
        let path = repo_root().join("spec/examples/valid").join(rel_path);
        let src = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("failed reading {}: {e}", path.display()));
        compile_src(rel_path, &src)
    }

    #[test]
    fn verifies_01_ledger_contract_debit() {
        let prog = compile_spec_example("01_ledger_contract.faro");
        let debit_id = prog
            .lookup_fn("01_ledger_contract.faro", "debit")
            .expect("debit");
        let (res, witnesses) = run_property_tests(&prog, debit_id, &VerifyConfig::default());
        assert!(res.passed, "expected pass, got {res:#?}");
        assert_eq!(res.skipped_reason, None);
        assert_eq!(res.cases_run, 48);
        assert_eq!(witnesses.len(), 48);
        assert!(
            res.passed_cases > 0,
            "expected Return path hit, got {res:#?}"
        );
        assert!(res.fail_cases > 0, "expected Fail path hit, got {res:#?}");
        assert!(
            res.discarded_inputs > 0,
            "expected amount == 0 discarded by require, got {res:#?}"
        );
        assert_eq!(res.passed_cases + res.fail_cases, res.cases_run);
        assert_eq!(res.counterexample, None);
    }

    #[test]
    fn verifies_09_verify_find() {
        let prog = compile_spec_example("09_verify_find.faro");
        let find_id = prog.lookup_fn("09_verify_find.faro", "find").expect("find");
        let (res, witnesses) = run_property_tests(&prog, find_id, &VerifyConfig::default());
        assert!(res.passed, "expected pass, got {res:#?}");
        assert_eq!(res.skipped_reason, None);
        assert_eq!(res.cases_run, 48);
        assert_eq!(witnesses.len(), 48);
        assert_eq!(res.passed_cases, 48);
        assert_eq!(res.fail_cases, 0);
        assert_eq!(res.counterexample, None);

        let (mut saw_match, mut saw_miss) = (false, false);
        for w in &witnesses {
            if let [Value::Slice { elems, .. }, key] = w.as_slice() {
                if elems.contains(key) {
                    saw_match = true;
                } else {
                    saw_miss = true;
                }
            }
        }
        assert!(
            saw_match && saw_miss,
            "expected both match and miss witnesses"
        );
    }

    #[test]
    fn catches_ensure_violation_with_counterexample() {
        let prog = compile_src(
            "buggy_ensure.faro",
            r#"
pub fn bad_abs(x: i32) -> i32
contract {
    ensure result >= 0
} {
    return x
}
"#,
        );
        let fn_id = prog.lookup_fn("buggy_ensure.faro", "bad_abs").unwrap();
        let (res, _) = run_property_tests(&prog, fn_id, &VerifyConfig::default());
        assert!(!res.passed, "expected failure, got {res:#?}");
        assert_eq!(res.skipped_reason, None);
        let ce = res.counterexample.expect("counterexample");
        assert_eq!(ce.trap_kind, "ContractViolation");
        assert_eq!(ce.args.len(), 1);
    }

    #[test]
    fn catches_onfail_violation_with_counterexample() {
        let prog = compile_src(
            "buggy_onfail.faro",
            r#"
pub enum OpErr { Bad }
pub struct BoxVal {
    pub v: u32,
}

pub fn mutate_then_fail(inout b: BoxVal, delta: u32) -> u32 ! OpErr
contract {
    require delta > 0
    onfail b.v == old(b.v)
} {
    b.v = b.v + delta
    fail OpErr.Bad
}
"#,
        );
        let fn_id = prog
            .lookup_fn("buggy_onfail.faro", "mutate_then_fail")
            .unwrap();
        let (res, _) = run_property_tests(&prog, fn_id, &VerifyConfig::default());
        assert!(!res.passed, "expected onfail failure, got {res:#?}");
        let ce = res.counterexample.expect("counterexample");
        assert_eq!(ce.trap_kind, "ContractViolation");
        assert_eq!(ce.args.len(), 2);
    }

    #[test]
    fn catches_div_by_zero_trap_with_counterexample() {
        let prog = compile_src(
            "div_zero.faro",
            r#"
pub fn unchecked_div(a: u32, b: u32) -> u32 {
    return a / b
}
"#,
        );
        let fn_id = prog.lookup_fn("div_zero.faro", "unchecked_div").unwrap();
        let (res, _) = run_property_tests(&prog, fn_id, &VerifyConfig::default());
        assert!(!res.passed, "expected DivByZero failure, got {res:#?}");
        let ce = res.counterexample.expect("counterexample");
        assert_eq!(ce.trap_kind, "DivByZero");
        assert_eq!(ce.args.len(), 2);
        assert_eq!(ce.args[1], "0");
    }

    #[test]
    fn skips_unbound_user_capability_cleanly() {
        let prog = compile_src(
            "unbound_cap.faro",
            r#"
cap Db {
    fn get(key: u32) -> u32
}

pub fn fetch(k: u32) -> u32 uses [Db] {
    return Db.get(k)
}
"#,
        );
        let fn_id = prog.lookup_fn("unbound_cap.faro", "fetch").unwrap();
        let (res, witnesses) = run_property_tests(&prog, fn_id, &VerifyConfig::default());
        assert!(res.passed, "unbound cap should skip cleanly: {res:#?}");
        assert!(res.skipped_reason.is_some());
        assert_eq!(res.cases_run, 0);
        assert!(witnesses.is_empty());
        assert_eq!(res.counterexample, None);

        let (det_res, det_witnesses, hit_unbound_cap) =
            run_property_tests_detailed(&prog, fn_id, &VerifyConfig::default());
        assert!(hit_unbound_cap);
        assert_eq!(det_res.skipped_reason, res.skipped_reason);
        assert!(det_witnesses.is_empty());
    }

    #[test]
    fn filters_struct_invariants_and_skips_unsatisfiable_requires() {
        let prog = compile_src(
            "inv_and_unsat.faro",
            r#"
pub struct Pos {
    pub x: u32,
    invariant x > 0
}

pub fn double_pos(p: Pos) -> u32
contract {
    ensure result >= 2
} {
    return p.x * 2
}

pub fn impossible(x: u32) -> u32
contract {
    require x > 1000
} {
    return x
}
"#,
        );
        let double_id = prog.lookup_fn("inv_and_unsat.faro", "double_pos").unwrap();
        let (res, witnesses) = run_property_tests(&prog, double_id, &VerifyConfig::default());
        assert!(res.passed, "expected pass, got {res:#?}");
        assert_eq!(res.cases_run, 48);
        assert_eq!(witnesses.len(), 48);
        assert!(
            res.discarded_inputs > 0,
            "expected x == 0 filtered by struct invariant: {res:#?}"
        );

        let imp_id = prog.lookup_fn("inv_and_unsat.faro", "impossible").unwrap();
        let (imp_res, imp_w) = run_property_tests(&prog, imp_id, &VerifyConfig::default());
        assert!(imp_res.passed);
        assert!(imp_res.skipped_reason.is_some());
        assert_eq!(imp_res.cases_run, 0);
        assert!(imp_w.is_empty());
    }

    #[test]
    fn skips_non_generatable_param_type_cleanly() {
        let prog = compile_src(
            "non_gen_param.faro",
            r#"
pub fn read_ptr(p: Ptr<u8>) -> Ptr<u8> {
    return p
}
"#,
        );
        let fn_id = prog.lookup_fn("non_gen_param.faro", "read_ptr").unwrap();
        let (res, witnesses) = run_property_tests(&prog, fn_id, &VerifyConfig::default());
        assert!(res.passed);
        assert!(res.skipped_reason.is_some());
        assert_eq!(res.cases_run, 0);
        assert!(witnesses.is_empty());
    }

    #[test]
    fn zero_param_function_runs_single_case() {
        let prog = compile_src(
            "zero_param.faro",
            r#"
pub fn answer() -> u32
contract {
    ensure result == 42
} {
    return 42
}
"#,
        );
        let fn_id = prog.lookup_fn("zero_param.faro", "answer").unwrap();
        let (res, witnesses) = run_property_tests(&prog, fn_id, &VerifyConfig::default());
        assert!(res.passed);
        assert_eq!(res.cases_run, 1);
        assert_eq!(res.passed_cases, 1);
        assert_eq!(res.fail_cases, 0);
        assert_eq!(witnesses.len(), 1);
        assert!(witnesses[0].is_empty());
    }

    #[test]
    fn verifies_recursive_node_struct_and_payloaded_enum_match() {
        let prog = compile_src(
            "rec_and_enum.faro",
            r#"
pub struct Node {
    pub val: u32,
    pub children: Vec<Node>,
}

pub enum Expr {
    Lit(u32),
    Pair(u32, u32),
}

pub fn node_val_nonneg(n: Node) -> u32
contract {
    ensure result >= n.val
} {
    if n.children.len() > 0 {
        return n.val + 1
    }
    return n.val
}

pub fn eval_expr(e: Expr) -> u32
contract {
    ensure match e {
        Expr.Lit(x) => result == x,
        Expr.Pair(a, b) => result == a + b,
    }
} {
    match e {
        Expr.Lit(x) => return x,
        Expr.Pair(a, b) => return a + b,
    }
}
"#,
        );

        let node_fn = prog
            .lookup_fn("rec_and_enum.faro", "node_val_nonneg")
            .unwrap();
        let (node_res, node_w) = run_property_tests(&prog, node_fn, &VerifyConfig::default());
        assert!(node_res.passed, "Node property test failed: {node_res:#?}");
        assert_eq!(node_res.cases_run, 48);
        assert_eq!(node_w.len(), 48);

        let expr_fn = prog.lookup_fn("rec_and_enum.faro", "eval_expr").unwrap();
        let (expr_res, expr_w) = run_property_tests(&prog, expr_fn, &VerifyConfig::default());
        assert!(expr_res.passed, "Expr property test failed: {expr_res:#?}");
        assert_eq!(expr_res.cases_run, 48);
        assert_eq!(expr_w.len(), 48);
    }

    #[test]
    fn filters_nested_struct_and_vec_struct_invariants_cleanly() {
        let prog = compile_src(
            "nested_inv.faro",
            r#"
pub struct Pos {
    pub x: u32,
    invariant x > 0
}

pub struct Wrapper {
    pub inner: Pos,
    pub items: Vec<Pos>,
}

pub fn check_wrapper(w: Wrapper) -> u32
contract {
    ensure result == w.inner.x
    ensure forall(0..w.items.len(), |i| w.items[i].x > 0)
} {
    return w.inner.x
}
"#,
        );
        let cfg = VerifyConfig::default();
        let fn_id = prog
            .lookup_fn("nested_inv.faro", "check_wrapper")
            .expect("check_wrapper");

        // Direct unit check on `check_value_invariants` for nested struct and Vec<Struct>.
        let mut valid_pos_fields = std::collections::BTreeMap::new();
        valid_pos_fields.insert("x".to_string(), Value::U32(5));
        let valid_pos = Value::Struct {
            type_name: "Pos".to_string(),
            fields: valid_pos_fields,
        };
        let mut invalid_pos_fields = std::collections::BTreeMap::new();
        invalid_pos_fields.insert("x".to_string(), Value::U32(0));
        let invalid_pos = Value::Struct {
            type_name: "Pos".to_string(),
            fields: invalid_pos_fields,
        };

        let mut valid_wrapper_fields = std::collections::BTreeMap::new();
        valid_wrapper_fields.insert("inner".to_string(), valid_pos.clone());
        valid_wrapper_fields.insert("items".to_string(), Value::Vec(vec![valid_pos.clone()]));
        let valid_wrapper = Value::Struct {
            type_name: "Wrapper".to_string(),
            fields: valid_wrapper_fields,
        };
        assert!(check_value_invariants(&valid_wrapper, &prog, &cfg));

        let mut bad_nested_fields = std::collections::BTreeMap::new();
        bad_nested_fields.insert("inner".to_string(), invalid_pos.clone());
        bad_nested_fields.insert("items".to_string(), Value::Vec(vec![valid_pos.clone()]));
        let bad_nested = Value::Struct {
            type_name: "Wrapper".to_string(),
            fields: bad_nested_fields,
        };
        assert!(!check_value_invariants(&bad_nested, &prog, &cfg));

        let mut bad_vec_fields = std::collections::BTreeMap::new();
        bad_vec_fields.insert("inner".to_string(), valid_pos);
        bad_vec_fields.insert("items".to_string(), Value::Vec(vec![invalid_pos]));
        let bad_vec = Value::Struct {
            type_name: "Wrapper".to_string(),
            fields: bad_vec_fields,
        };
        assert!(!check_value_invariants(&bad_vec, &prog, &cfg));

        let (res, witnesses) = run_property_tests(&prog, fn_id, &cfg);
        assert!(res.passed, "Wrapper property test failed: {res:#?}");
        assert_eq!(res.cases_run, 48);
        assert_eq!(witnesses.len(), 48);
        assert!(
            res.discarded_inputs > 0,
            "expected invalid nested Pos inputs to be discarded: {res:#?}"
        );
    }

    #[test]
    fn max_depth_generation_failure_retries_instead_of_aborting() {
        let prog = compile_src(
            "depth_retry.faro",
            r#"
pub enum Deep {
    Step(Option<Shared<Deep>>),
}

pub struct S6 { pub x: u32 }
pub struct S5 { pub f: S6 }
pub struct S4 { pub f: S5 }
pub struct S3 { pub f: S4 }
pub struct S2 { pub f: S3 }
pub struct S1 { pub f: S2 }
pub struct S0 { pub f: S1 }

pub fn accept_deep(d: Deep) -> u32
contract {
    ensure result == 1
} {
    return 1
}

pub fn too_deep(s: S0) -> u32
contract {
    ensure result == s.f.f.f.f.f.f.x
} {
    return s.f.f.f.f.f.f.x
}
"#,
        );
        let cfg = VerifyConfig {
            cases_per_fn: 12,
            max_attempts_factor: 8,
            ..VerifyConfig::default()
        };
        let fn_id = prog.lookup_fn("depth_retry.faro", "accept_deep").unwrap();
        let (res, _) = run_property_tests(&prog, fn_id, &cfg);
        assert!(res.passed);
        assert_ne!(
            res.skipped_reason.as_deref(),
            Some("function has non-generatable parameter type")
        );
        assert_eq!(res.cases_run, 12);

        // `S0` is generatable upfront, hits `MAX_DEPTH` in `generate_args`, retries all attempts,
        // and does NOT misreport `"function has non-generatable parameter type"`.
        let deep_id = prog.lookup_fn("depth_retry.faro", "too_deep").unwrap();
        let (deep_res, _) = run_property_tests(&prog, deep_id, &cfg);
        assert!(deep_res.passed);
        assert_eq!(deep_res.cases_run, 0);
        assert_eq!(deep_res.discarded_inputs, 12 * 8);
        assert_eq!(
            deep_res.skipped_reason.as_deref(),
            Some("could not generate inputs satisfying preconditions")
        );
    }
}

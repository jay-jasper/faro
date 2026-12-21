use faro_check::{check_workspace_detailed, SourceFile};
use faro_mir::{lower_workspace, MirProgram};
use faro_verify::smt::{prove_workspace_tier3, z3_available, SmtStatus};
use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .to_path_buf()
}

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
    lower_workspace(&checked).expect("MIR lowering should succeed")
}

#[test]
fn proves_09_verify_find_with_z3() {
    if Path::new("/opt/homebrew/bin/z3").exists() {
        assert!(
            z3_available(),
            "z3_available() must return true when /opt/homebrew/bin/z3 exists"
        );
    }

    let path = repo_root().join("spec/examples/valid/09_verify_find.faro");
    let src = fs::read_to_string(&path).expect("read 09_verify_find.faro");
    let program = compile_src("09_verify_find.faro", &src);

    let find_id = program
        .lookup_fn("09_verify_find.faro", "find")
        .expect("find fn");
    let find_fn = program.get_fn(find_id).expect("MirFn");
    assert!(
        find_fn.is_verify,
        "@verify must set MirFn::is_verify = true"
    );

    let reports = prove_workspace_tier3(&program, 5_000);
    assert_eq!(reports.len(), 1, "expected 1 @verify function report");
    let report = &reports[0];
    assert_eq!(report.fn_name, "find");

    if z3_available() {
        assert_eq!(
            report.status,
            SmtStatus::Proved,
            "expected Proved for 09_verify_find.faro; script:\n{}",
            report.smt2_script
        );
        assert!(
            report.obligations_checked >= 4,
            "expected >= 4 obligations checked, got {}",
            report.obligations_checked
        );
        assert!(report.smt2_script.contains("(set-logic AUFLIA)"));
    } else {
        assert_eq!(report.status, SmtStatus::SolverUnavailable);
    }
}

#[test]
fn proves_pure_arithmetic_clamp_and_abs_diff_with_z3() {
    let src = r#"
@verify
pub fn clamp(x: i64, lo: i64, hi: i64) -> i64
contract {
    require lo <= hi
    ensure result >= lo && result <= hi
} {
    if x < lo { return lo }
    if x > hi { return hi }
    return x
}

@verify
pub fn abs_diff(a: i64, b: i64) -> i64
contract {
    ensure result >= 0
} {
    if a >= b { return a - b } else { return b - a }
}

@verify
pub fn add_positive(x: i64, delta: i64) -> i64
contract {
    require delta > 0
    ensure result > old(x)
} {
    return x + delta
}
"#;
    let program = compile_src("arith_verify.faro", src);
    let reports = prove_workspace_tier3(&program, 5_000);
    assert_eq!(reports.len(), 3);

    for report in &reports {
        if z3_available() {
            assert_eq!(
                report.status,
                SmtStatus::Proved,
                "expected Proved for `{}`; script:\n{}",
                report.fn_name,
                report.smt2_script
            );
            assert!(report.obligations_checked >= 1);
        } else {
            assert_eq!(report.status, SmtStatus::SolverUnavailable);
        }
    }
}

#[test]
fn disproves_buggy_verify_fn_with_counterexample() {
    let buggy_clamp_src = r#"
@verify
pub fn buggy_clamp(x: i64, lo: i64, hi: i64) -> i64
contract {
    require lo <= hi
    ensure result >= lo && result <= hi
} {
    return x
}
"#;
    let buggy_clamp_prog = compile_src("buggy_clamp.faro", buggy_clamp_src);
    let clamp_reports = prove_workspace_tier3(&buggy_clamp_prog, 5_000);
    assert_eq!(clamp_reports.len(), 1);
    if z3_available() {
        match &clamp_reports[0].status {
            SmtStatus::Counterexample(msg) => {
                assert!(
                    msg.contains("failed"),
                    "expected failure description in counterexample, got: {msg}"
                );
            }
            other => panic!("expected Counterexample for buggy_clamp, got {other:?}"),
        }
    } else {
        assert_eq!(clamp_reports[0].status, SmtStatus::SolverUnavailable);
    }

    let buggy_find_src = r#"
@verify
pub fn buggy_find(xs: Slice<u32>, key: u32) -> Option<usize>
contract {
    ensure match result {
        Some(i) => i < xs.len() && xs[i] == key,
        None    => forall(0..xs.len(), |j| xs[j] != key),
    }
} {
    return None
}
"#;
    let buggy_find_prog = compile_src("buggy_find.faro", buggy_find_src);
    let find_reports = prove_workspace_tier3(&buggy_find_prog, 5_000);
    assert_eq!(find_reports.len(), 1);
    if z3_available() {
        match &find_reports[0].status {
            SmtStatus::Counterexample(msg) => {
                assert!(
                    msg.contains("failed"),
                    "expected failure description in counterexample, got: {msg}"
                );
            }
            other => panic!("expected Counterexample for buggy_find, got {other:?}"),
        }
    } else {
        assert_eq!(find_reports[0].status, SmtStatus::SolverUnavailable);
    }
}

#[test]
fn disproves_off_by_one_loop_bounds_and_non_decreasing_variant() {
    let bad_loop_src = r#"
@verify
pub fn bad_search(xs: Slice<u32>, key: u32) -> bool
contract {
    ensure result == exists(0..xs.len(), |j| xs[j] == key)
} {
    let mut i: usize = 0
    while i <= xs.len()
        invariant i <= xs.len()
        decreases xs.len() - i
    {
        if xs[i] == key { return true }
        i = i + 1
    }
    return false
}
"#;
    let prog = compile_src("bad_search.faro", bad_loop_src);
    let reports = prove_workspace_tier3(&prog, 5_000);
    assert_eq!(reports.len(), 1);
    if z3_available() {
        assert!(
            matches!(reports[0].status, SmtStatus::Counterexample(_)),
            "expected Counterexample for out-of-bounds loop, got {:?}",
            reports[0].status
        );
    }

    let non_decreasing_src = r#"
@verify
pub fn bad_decreases(n: usize) -> usize
contract {
    ensure result == n
} {
    let mut i: usize = 0
    while i < n
        invariant i <= n
        decreases i
    {
        i = i + 1
    }
    return i
}
"#;
    let non_dec_prog = compile_src("bad_decreases.faro", non_decreasing_src);
    let non_dec_reports = prove_workspace_tier3(&non_dec_prog, 5_000);
    assert_eq!(non_dec_reports.len(), 1);
    if z3_available() {
        assert!(
            matches!(non_dec_reports[0].status, SmtStatus::Counterexample(_)),
            "expected Counterexample for non-decreasing loop variant, got {:?}",
            non_dec_reports[0].status
        );
    }
}

#[test]
fn disproves_unguarded_oob_in_loop_header_quantifier_and_violated_helper_require() {
    // 1. Unguarded OOB in loop condition (`while xs[i] != 0`)
    let oob_loop_cond_src = r#"
@verify
pub fn loop_cond_oob(xs: Slice<u32>) -> usize
contract {
    ensure result <= xs.len()
} {
    let mut i: usize = 0
    while xs[i] != 0
        invariant i <= xs.len()
        decreases xs.len() - i
    {
        i = i + 1
    }
    return i
}
"#;
    let prog1 = compile_src("loop_cond_oob.faro", oob_loop_cond_src);
    let rep1 = prove_workspace_tier3(&prog1, 5_000);
    assert_eq!(rep1.len(), 1);
    if z3_available() {
        assert!(
            matches!(rep1[0].status, SmtStatus::Counterexample(_)),
            "expected Counterexample for unguarded OOB in loop condition, got {:?}\nscript:\n{}",
            rep1[0].status,
            rep1[0].smt2_script
        );
    }

    // 2. Unguarded OOB in quantifier (`ensure forall(0..n, |j| xs[j] != key)` with `n == 100`)
    let oob_quant_src = r#"
@verify
pub fn quant_oob(xs: Slice<u32>, key: u32, n: usize) -> bool
contract {
    require n == 100
    ensure forall(0..n, |j| xs[j] != key)
} {
    return true
}
"#;
    let prog2 = compile_src("quant_oob.faro", oob_quant_src);
    let rep2 = prove_workspace_tier3(&prog2, 5_000);
    assert_eq!(rep2.len(), 1);
    if z3_available() {
        assert!(
            matches!(rep2[0].status, SmtStatus::Counterexample(_)),
            "expected Counterexample for unguarded OOB in quantifier, got {:?}\nscript:\n{}",
            rep2[0].status,
            rep2[0].smt2_script
        );
    }

    // 3. Calling a helper whose `require` is violated
    let violated_req_src = r#"
pub fn require_pos(x: i64) -> i64
contract {
    require x > 0
} {
    return x - 1
}

@verify
pub fn call_helper_bad(n: i64) -> i64
contract {
    ensure result >= -1
} {
    return require_pos(n)
}
"#;
    let prog3 = compile_src("violated_req.faro", violated_req_src);
    let rep3 = prove_workspace_tier3(&prog3, 5_000);
    assert_eq!(rep3.len(), 1);
    if z3_available() {
        assert!(
            matches!(rep3[0].status, SmtStatus::Counterexample(_)),
            "expected Counterexample for violated helper require, got {:?}\nscript:\n{}",
            rep3[0].status,
            rep3[0].smt2_script
        );
    }
}

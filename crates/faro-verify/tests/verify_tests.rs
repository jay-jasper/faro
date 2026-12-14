use faro_check::SourceFile;
use faro_verify::{verify_single_source, verify_workspace, VerifyConfig, VerifyStatus};
use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .to_path_buf()
}

fn read_spec_example(rel_path: &str) -> String {
    let path = repo_root().join("spec/examples/valid").join(rel_path);
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("failed reading {}: {e}", path.display()))
}

#[test]
fn verifies_01_ledger_contract_debit() {
    let src = read_spec_example("01_ledger_contract.faro");
    let report = verify_single_source(
        "01_ledger_contract.faro",
        &src,
        Some("debit"),
        &VerifyConfig::default(),
    );
    assert!(report.ok, "expected ok report, got {report:#?}");
    assert!(report.diagnostics.is_empty());
    assert_eq!(report.results.len(), 1);
    let r = &report.results[0];
    assert_eq!(r.fn_name, "debit");
    assert_eq!(r.status, VerifyStatus::Passed);
    assert!(r.property.passed);
    let mut_report = r.mutation.as_ref().expect("mutation report");
    assert!(mut_report.total_mutants > 0, "{mut_report:#?}");
    assert!(mut_report.killed_mutants > 0, "{mut_report:#?}");
    // `debit`'s contract alone leaves 3 genuine spec gaps (`if acc.frozen`, `<` vs `<=`, `acc.updated_at`).
    assert_eq!(mut_report.kill_rate_pct, 50, "{mut_report:#?}");
    assert_eq!(mut_report.survivors.len(), 3, "{mut_report:#?}");
}

#[test]
fn verifies_01_ledger_contract_debit_with_unit_tests_reaches_high_kill_rate() {
    let mut src = read_spec_example("01_ledger_contract.faro");
    src.push_str(
        r#"
struct FakeClock {
    pub t: u64,
}
impl Clock for FakeClock {
    fn now(self) -> u64 {
        return self.t
    }
}

@test
fn test_debit_behavior() {
    let clk = FakeClock(t: 1234)
    with { Clock: clk } {
        let mut frozen_acc = Account(id: 1, balance: 100, frozen: true, updated_at: 0)
        let res_frozen = debit(inout frozen_acc, 10)
        assert(match res_frozen { Err(LedgerErr.Frozen) => true, _ => false })

        let mut exact_acc = Account(id: 2, balance: 50, frozen: false, updated_at: 0)
        let res_ok = debit(inout exact_acc, 50)
        assert(match res_ok { Ok(0) => true, _ => false })
        assert(exact_acc.updated_at == 1234)
    }
}
"#,
    );
    let report = verify_single_source(
        "01_ledger_contract.faro",
        &src,
        Some("debit"),
        &VerifyConfig::default(),
    );
    assert!(report.ok, "expected ok report, got {report:#?}");
    assert!(report.diagnostics.is_empty());
    assert_eq!(report.results.len(), 1);
    let r = &report.results[0];
    assert_eq!(r.status, VerifyStatus::Passed);
    let mut_report = r.mutation.as_ref().expect("mutation report");
    assert!(mut_report.total_mutants > 0, "{mut_report:#?}");
    assert!(
        mut_report.kill_rate_pct >= 80,
        "expected >=80% kill rate on debit with @test coverage, got {mut_report:#?}"
    );
}

#[test]
fn verifies_09_verify_find() {
    let src = read_spec_example("09_verify_find.faro");
    let report = verify_single_source(
        "09_verify_find.faro",
        &src,
        Some("find"),
        &VerifyConfig::default(),
    );
    assert!(report.ok, "expected ok report, got {report:#?}");
    assert!(report.diagnostics.is_empty());
    assert_eq!(report.results.len(), 1);
    let r = &report.results[0];
    assert_eq!(r.fn_name, "find");
    assert_eq!(r.status, VerifyStatus::Passed);
    assert!(r.property.passed);
    let mut_report = r.mutation.as_ref().expect("mutation report");
    assert!(mut_report.total_mutants > 0, "{mut_report:#?}");
    assert!(
        mut_report.kill_rate_pct >= 80,
        "expected >=80% kill rate on find, got {mut_report:#?}"
    );
}

#[test]
fn catches_buggy_debit_mutating_updated_at_before_failing_insufficient() {
    let src = r#"
pub enum LedgerErr { Insufficient, Frozen }

pub struct Account {
    pub id: u64,
    pub balance: u64,
    pub frozen: bool,
    pub updated_at: u64,
}

pub fn debit(inout acc: Account, amount: u64) -> u64 ! LedgerErr uses [Clock]
contract {
    require amount > 0
    ensure  result == old(acc.balance) - amount
    ensure  acc.balance == result
    onfail  acc.balance == old(acc.balance)
    onfail  acc.updated_at == old(acc.updated_at)
} {
    if acc.frozen { fail LedgerErr.Frozen }
    acc.updated_at = Clock.now()
    if acc.balance < amount { fail LedgerErr.Insufficient }
    acc.balance = acc.balance - amount
    return acc.balance
}
"#;
    let report = verify_single_source("buggy_debit.faro", src, None, &VerifyConfig::default());
    assert!(!report.ok, "expected failure, got {report:#?}");
    assert!(report.diagnostics.is_empty());
    assert_eq!(report.results.len(), 1);
    let r = &report.results[0];
    assert_eq!(r.status, VerifyStatus::Failed);
    assert!(!r.property.passed);
    let ce = r
        .property
        .counterexample
        .as_ref()
        .expect("counterexample expected");
    assert_eq!(ce.trap_kind, "ContractViolation");
    assert!(r.mutation.is_none());
}

#[test]
fn weak_contract_passes_properties_with_low_kill_rate_and_survivors() {
    let src = r#"
pub fn add(a: i64, b: i64) -> i64
contract {
    ensure result >= -1000
} {
    return a + b
}
"#;
    let report = verify_single_source("weak.faro", src, None, &VerifyConfig::default());
    assert!(report.ok, "expected ok, got {report:#?}");
    assert_eq!(report.results.len(), 1);
    let r = &report.results[0];
    assert_eq!(r.status, VerifyStatus::Passed);
    let mut_report = r.mutation.as_ref().expect("mutation report");
    assert!(mut_report.total_mutants > 0);
    assert!(
        mut_report.kill_rate_pct < 80,
        "expected <80% kill rate on weak contract, got {mut_report:#?}"
    );
    assert!(
        !mut_report.survivors.is_empty(),
        "expected surviving mutants on weak contract"
    );
}

#[test]
fn verification_is_deterministic_across_runs() {
    let src = read_spec_example("09_verify_find.faro");
    let cfg = VerifyConfig::default();
    let r1 = verify_single_source("09_verify_find.faro", &src, None, &cfg);
    let r2 = verify_single_source("09_verify_find.faro", &src, None, &cfg);
    assert_eq!(r1.ok, r2.ok);
    assert_eq!(r1.diagnostics, r2.diagnostics);
    assert_eq!(r1.results.len(), r2.results.len());
    for (a, b) in r1.results.iter().zip(r2.results.iter()) {
        assert_eq!(a.fn_name, b.fn_name);
        assert_eq!(a.owner, b.owner);
        assert_eq!(a.module, b.module);
        assert_eq!(a.status, b.status);
        assert_eq!(a.property.passed, b.property.passed);
        assert_eq!(a.property.skipped_reason, b.property.skipped_reason);
        assert_eq!(a.property.cases_run, b.property.cases_run);
        assert_eq!(a.property.passed_cases, b.property.passed_cases);
        assert_eq!(a.property.fail_cases, b.property.fail_cases);
        assert_eq!(a.property.discarded_inputs, b.property.discarded_inputs);
        assert_eq!(a.property.counterexample, b.property.counterexample);
        assert_eq!(a.mutation, b.mutation);
    }
}

#[test]
fn verifies_workspace_targets_contract_fns_and_supports_symbol_filters() {
    let files = [
        SourceFile {
            name: "math.faro".into(),
            content: r#"
pub struct Counter {
    pub val: u32,
}

impl Counter {
    pub fn inc(inout self, delta: u32) -> u32
    contract {
        require self.val < 1000 && delta > 0 && delta < 1000
        ensure result == old(self.val) + delta
        ensure self.val == result
    } {
        self.val = self.val + delta
        return self.val
    }
}

pub fn helper_no_contract(x: u32) -> u32 {
    return x + 1
}

pub fn skipped_ptr(p: Ptr<u8>) -> Ptr<u8>
contract {
    require true
} {
    return p
}
"#
            .into(),
        },
        SourceFile {
            name: "app.faro".into(),
            content: r#"
use math.Counter

pub fn step(x: u32) -> u32
contract {
    require x < 1000
    ensure result == x + 2
} {
    return x + 2
}
"#
            .into(),
        },
    ];

    let cfg = VerifyConfig::default();
    let all = verify_workspace(&files, None, &cfg);
    assert!(all.ok, "expected ok workspace verify, got {all:#?}");
    let names: Vec<&str> = all.results.iter().map(|r| r.fn_name.as_str()).collect();
    assert_eq!(names, vec!["inc", "skipped_ptr", "step"]);
    assert_eq!(all.results[0].owner.as_deref(), Some("Counter"));
    assert_eq!(all.results[0].status, VerifyStatus::Passed);
    assert_eq!(all.results[1].status, VerifyStatus::Skipped);
    assert!(all.results[1].mutation.is_none());
    assert_eq!(all.results[2].status, VerifyStatus::Passed);

    // Filter by Owner.method and Owner::method
    let by_dot = verify_workspace(&files, Some("Counter.inc"), &cfg);
    assert_eq!(by_dot.results.len(), 1);
    assert_eq!(by_dot.results[0].fn_name, "inc");

    let by_colon = verify_workspace(&files, Some("Counter::inc"), &cfg);
    assert_eq!(by_colon.results.len(), 1);
    assert_eq!(by_colon.results[0].fn_name, "inc");

    // Filter by module::fn including a function with no contract
    let by_mod = verify_workspace(&files, Some("math.faro::helper_no_contract"), &cfg);
    assert_eq!(by_mod.results.len(), 1);
    assert_eq!(by_mod.results[0].fn_name, "helper_no_contract");
    assert_eq!(by_mod.results[0].status, VerifyStatus::Passed);
}

#[test]
fn reports_frontend_diagnostics_and_sets_ok_false() {
    let report = verify_single_source(
        "bad.faro",
        "pub fn broken( -> u32 { return 1 }",
        None,
        &VerifyConfig::default(),
    );
    assert!(!report.ok);
    assert!(!report.diagnostics.is_empty());
    assert!(report.results.is_empty());
}

#[test]
fn verifies_user_cap_contract_via_passing_at_tests_when_props_hit_unbound_cap() {
    let src = r#"
pub cap Gate {
    fn check(self, x: u64) -> bool
}

pub fn guarded_inc(x: u64) -> u64 uses [Gate]
contract {
    ensure result == x + 1
} {
    if Gate.check(x) {
        return x + 1
    }
    return 0
}

struct AlwaysAllow {}
impl Gate for AlwaysAllow {
    fn check(self, x: u64) -> bool {
        let _ = x
        return true
    }
}

@test
fn test_guarded_inc() {
    with { Gate: AlwaysAllow() } {
        assert(guarded_inc(4) == 5)
        assert(guarded_inc(0) == 1)
    }
}
"#;
    let report = verify_single_source("cap_verify.faro", src, None, &VerifyConfig::default());
    assert!(report.ok, "expected ok, got {report:#?}");
    assert_eq!(report.results.len(), 1);
    let r = &report.results[0];
    assert_eq!(r.status, VerifyStatus::Passed);
    let mut_report = r.mutation.as_ref().expect("mutation report");
    assert!(mut_report.total_mutants > 0);
    assert!(mut_report.kill_rate_pct >= 80, "{mut_report:#?}");
}

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use faro_c11::caps::{analyze_caps, CapDispatchMode};
use faro_c11::{compile_c11_exe, emit_c11, write_runtime_files, CcConfig, CodegenOptions};
use faro_check::{check_workspace_detailed, SourceFile};
use faro_mir::{lower_workspace, ContractMode, Interpreter, MirProgram, RuntimeConfig, TrapKind};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempContractDir {
    path: PathBuf,
}

impl TempContractDir {
    fn new(label: &str) -> Self {
        let pid = std::process::id();
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("faro_c11_contract_{label}_{pid}_{seq}"));
        fs::create_dir_all(&path).expect("create temp contract test dir");
        Self { path }
    }
}

impl Drop for TempContractDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn lower_src(label: &str, src: &str) -> MirProgram {
    let checked = check_workspace_detailed(&[SourceFile {
        name: format!("{label}.faro"),
        content: src.to_string(),
    }]);
    assert!(
        checked.diagnostics.is_empty(),
        "faro_check diagnostics for {label}: {:?}",
        checked.diagnostics
    );
    lower_workspace(&checked)
        .unwrap_or_else(|err| panic!("lower_workspace failed for {label}: {err}"))
}

fn compile_and_run_pedantic(
    label: &str,
    mir: &MirProgram,
    opts: &CodegenOptions,
) -> (faro_c11::CodegenOutput, Output) {
    let emitted =
        emit_c11(mir, opts).unwrap_or_else(|err| panic!("emit_c11 failed for {label}: {err}"));

    let dir = TempContractDir::new(label);
    write_runtime_files(&dir.path).expect("write runtime files");
    let c_path = dir.path.join("program.c");
    let exe_path = dir.path.join("program_exe");
    fs::write(&c_path, &emitted.c_source).expect("write generated C11 source");

    let mut cfg = CcConfig::default();
    cfg.flags.push("-Wpedantic".to_string());
    compile_c11_exe(&c_path, &exe_path, &cfg).unwrap_or_else(|err| {
        panic!(
            "compile_c11_exe (-Wpedantic) failed for {label}: {err}\n\nGenerated C:\n{}",
            emitted.c_source
        )
    });

    let out = Command::new(&exe_path)
        .output()
        .unwrap_or_else(|err| panic!("failed to execute {label}: {err}"));
    (emitted, out)
}

fn assert_c11_trap_101(label: &str, src: &str, mode: ContractMode) {
    let mir = lower_src(label, src);
    let mut interp = Interpreter::new(
        mir.clone(),
        RuntimeConfig {
            contract_mode: mode,
            ..RuntimeConfig::default()
        },
    );
    let trap = interp
        .run_main()
        .expect_err(&format!("expected faro-mir trap for {label}"));
    assert!(
        matches!(
            trap.kind,
            TrapKind::ContractViolation | TrapKind::InvariantViolation
        ),
        "expected contract/invariant trap for {label}, got {trap:?}"
    );

    let (emitted, out) = compile_and_run_pedantic(
        label,
        &mir,
        &CodegenOptions {
            emit_main: true,
            emit_tests: false,
            check_leaks: true,
            contract_mode: mode,
            test_filter: None,
            freestanding: false,
            ..Default::default()
        },
    );
    assert_eq!(
        out.status.code(),
        Some(101),
        "{label} expected trap exit 101, got {:?}\nstderr: {}\nC:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr),
        emitted.c_source
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("faro trap [contract]"),
        "{label} expected `faro trap [contract]` in stderr, got: {stderr}"
    );
}

#[test]
fn passing_contracts_old_string_snapshots_invariants_and_decreases_zero_leaks() {
    let src = r#"
pub enum OpErr {
    ZeroDelta,
    Overflow,
}

pub struct Counter {
    pub value: u64,
    pub label: String,
    invariant value <= 100
    invariant label.len() > 0
}

fn bump_nonzero(inout c: Counter, delta: u64) -> u64 ! OpErr
contract {
    require delta > 0
    ensure  result == old(c.value) + delta
    ensure  c.label.len() == old(c.label).len() + 1
    onfail  c.value == old(c.value)
    onfail  c.label == old(c.label)
} {
    if delta == 0 {
        fail OpErr.ZeroDelta
    }
    if c.value + delta > 100 {
        fail OpErr.Overflow
    }
    c.value = c.value + delta
    c.label = String.concat([c.label.as_str(), "!"])
    return c.value
}

fn check_limit(cur: u64, delta: u64) -> () ! OpErr {
    if delta == 0 {
        fail OpErr.ZeroDelta
    }
    if cur + delta > 100 {
        fail OpErr.Overflow
    }
}

fn try_bump(inout c: Counter, delta: u64) -> u64 ! OpErr
contract {
    ensure  result == old(c.value) + delta
    ensure  c.label.len() == old(c.label).len() + 1
    onfail  c.value == old(c.value)
    onfail  c.label == old(c.label)
} {
    check_limit(c.value, delta)?
    c.value = c.value + delta
    c.label = String.concat([c.label.as_str(), "!"])
    return c.value
}

fn take_str_len(take s: String) -> usize
contract {
    require s.len() > 0
    ensure  result == s.len()
} {
    let n = s.len()
    return n
}

fn sum_nested(rows: usize, cols: usize) -> usize
contract {
    ensure result == rows * cols
} {
    let mut total: usize = 0
    let mut i: usize = 0
    while i < rows
        invariant i <= rows
        invariant total == i * cols
        decreases rows - i
    {
        let mut j: usize = 0
        while j < cols
            invariant j <= cols
            decreases cols - j
        {
            total = total + 1
            j = j + 1
        }
        i = i + 1
    }
    return total
}

fn sum_vec_with_old(xs: Vec<i64>, bonus: i64) -> i64
contract {
    ensure result >= old(xs[0]) + bonus
    ensure forall(0..xs.len(), |i| xs[i] >= old(xs[0]) || xs[i] < old(xs[0]))
} {
    let mut acc: i64 = bonus
    let mut i: usize = 0
    while i < xs.len()
        invariant i <= xs.len()
        decreases xs.len() - i
    {
        acc = acc + xs[i]
        i = i + 1
    }
    return acc
}

pub fn main() uses [Alloc] {
    let mut c = Counter(value: 10, label: String.concat(["acct", "-1"]))
    let v = match bump_nonzero(inout c, 5) {
        Ok(val) => val,
        Err(_) => 0,
    }
    assert(v == 15)
    assert(c.label == "acct-1!")

    // Failing path restores / preserves old(c.label) (heap String) and old(c.value)
    match bump_nonzero(inout c, 95) {
        Ok(_) => assert(false),
        Err(e) => {
            assert(c.value == 15)
            assert(c.label == "acct-1!")
            match e {
                OpErr.Overflow => {}
                OpErr.ZeroDelta => assert(false),
            }
        }
    }

    // Auto-propagating `?` failure path with onfail + heap String old(...)
    match try_bump(inout c, 90) {
        Ok(_) => assert(false),
        Err(e) => {
            assert(c.value == 15)
            assert(c.label == "acct-1!")
            match e {
                OpErr.Overflow => {}
                OpErr.ZeroDelta => assert(false),
            }
        }
    }

    // Take RC param inspected by ensure
    let owned = String.concat(["hello", "-faro"])
    assert(take_str_len(owned) == 10)

    // Closure (`forall`) inside ensure reading `old(...)`
    let mut nums: Vec<i64> = Vec.new()
    nums.push(1)
    nums.push(2)
    nums.push(3)
    assert(sum_vec_with_old(nums, 4) == 10)

    // Nested loops with decreases (tests inner loop reset on re-entry!)
    assert(sum_nested(3, 4) == 12)
}
"#;

    let mir = lower_src("passing_contracts", src);
    let mut interp = Interpreter::new(
        mir.clone(),
        RuntimeConfig {
            contract_mode: ContractMode::All,
            ..RuntimeConfig::default()
        },
    );
    interp.run_main().expect("faro-mir run_main should succeed");

    let (emitted, out) = compile_and_run_pedantic(
        "passing_contracts",
        &mir,
        &CodegenOptions {
            emit_main: true,
            emit_tests: false,
            check_leaks: true,
            contract_mode: ContractMode::All,
            test_filter: None,
            freestanding: false,
            ..Default::default()
        },
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "passing_contracts failed with {:?}\nstderr: {}\nC:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr),
        emitted.c_source
    );
}

#[test]
fn contract_violations_trap_exit_101_under_all_mode() {
    // 1. Violated require
    assert_c11_trap_101(
        "trap_require",
        r#"
fn pos(x: i64) -> i64
contract {
    require x > 0
} {
    return x
}
pub fn main() {
    let _ = pos(0)
}
"#,
        ContractMode::All,
    );

    // 2. Violated ensure
    assert_c11_trap_101(
        "trap_ensure",
        r#"
fn bad_inc(x: i64) -> i64
contract {
    ensure result == x + 1
} {
    return x
}
pub fn main() {
    let _ = bad_inc(5)
}
"#,
        ContractMode::All,
    );

    // 3. Violated onfail (buggy fn mutates inout before fail)
    assert_c11_trap_101(
        "trap_onfail",
        r#"
enum E { Boom }
fn buggy(inout x: i64) -> i64 ! E
contract {
    onfail x == old(x)
} {
    x = x + 1
    fail E.Boom
}
pub fn main() {
    let mut v: i64 = 10
    match buggy(inout v) {
        Ok(_) => {}
        Err(_) => {}
    }
}
"#,
        ContractMode::All,
    );

    // 4. Violated onfail via auto-propagating `?` fail
    assert_c11_trap_101(
        "trap_onfail_autoprop",
        r#"
enum E { Boom }
fn leaf() -> i64 ! E {
    fail E.Boom
}
fn buggy_prop(inout x: i64) -> i64 ! E
contract {
    onfail x == old(x)
} {
    x = x + 1
    let r = leaf()?
    return r
}
pub fn main() {
    let mut v: i64 = 10
    match buggy_prop(inout v) {
        Ok(_) => {}
        Err(_) => {}
    }
}
"#,
        ContractMode::All,
    );

    // 5. Violated struct invariant (constructor)
    assert_c11_trap_101(
        "trap_struct_inv_ctor",
        r#"
pub struct Pos {
    pub x: i64,
    invariant x > 0
}
pub fn main() {
    let _p = Pos(x: -1)
}
"#,
        ContractMode::All,
    );

    // 6. Violated struct invariant (post-mutation exit)
    assert_c11_trap_101(
        "trap_struct_inv_exit",
        r#"
pub struct Pos {
    pub x: i64,
    invariant x > 0
}
fn break_pos(inout p: Pos) {
    p.x = 0
}
pub fn main() {
    let mut p = Pos(x: 5)
    break_pos(inout p)
}
"#,
        ContractMode::All,
    );

    // 7. Violated loop invariant
    assert_c11_trap_101(
        "trap_loop_inv",
        r#"
pub fn main() {
    let mut i: i64 = 0
    while i < 3
        invariant i < 2
    {
        i = i + 1
    }
}
"#,
        ContractMode::All,
    );

    // 8. Violated loop decreases (non-decreasing)
    assert_c11_trap_101(
        "trap_loop_dec_nondec",
        r#"
pub fn main() {
    let mut i: i64 = 0
    while i < 3
        decreases 5
    {
        i = i + 1
    }
}
"#,
        ContractMode::All,
    );

    // 9. Violated loop decreases (negative)
    assert_c11_trap_101(
        "trap_loop_dec_negative",
        r#"
pub fn main() {
    let mut i: i64 = 0
    while i < 2
        decreases 0 - i - 1
    {
        i = i + 1
    }
}
"#,
        ContractMode::All,
    );
}

#[test]
fn contract_mode_pub_only_and_none_gating() {
    let gating_src = r#"
pub enum E { Fail }

pub struct PubPos {
    pub x: i64,
    invariant x > 0
}

struct PrivPos {
    x: i64,
    invariant x > 0
}

pub fn pub_checked(x: i64) -> i64
contract {
    require x > 0
    ensure  result == x + 100
} {
    return x
}

fn priv_checked(x: i64) -> i64
contract {
    require x > 0
    ensure  result == x + 100
} {
    return x
}

pub fn pub_onfail(inout x: i64) -> i64 ! E
contract {
    onfail x == old(x)
} {
    x = x + 1
    fail E.Fail
}

fn break_pub_pos(inout p: PubPos) {
    p.x = -5
}

pub fn main() {
    // Private fn violated require + violated ensure
    let _a = priv_checked(-1)
    // Pub fn passing require, violated ensure
    let _b = pub_checked(1)
    // Private struct violated ctor invariant
    let _c = PrivPos(x: -1)
    // Pub struct valid ctor, violated post-mutation invariant
    let mut pp = PubPos(x: 5)
    break_pub_pos(inout pp)
    // Violated onfail + old(...)
    let mut v: i64 = 10
    match pub_onfail(inout v) {
        Ok(_) => {}
        Err(_) => {}
    }
    // Violated loop invariant and decreases
    let mut i: i64 = 0
    while i < 2
        invariant i == 999
        decreases 1
    {
        i = i + 1
    }
}
"#;

    let mir = lower_src("gating_ok", gating_src);

    // Under PubOnly: all non-pub-require / non-pub-ctor-invariant violations are skipped -> exit 0!
    let mut interp_pub = Interpreter::new(
        mir.clone(),
        RuntimeConfig {
            contract_mode: ContractMode::PubOnly,
            ..RuntimeConfig::default()
        },
    );
    interp_pub
        .run_main()
        .expect("PubOnly should skip ensure/onfail/priv require/loop contracts");

    let (emitted_pub, out_pub) = compile_and_run_pedantic(
        "gating_pub_only",
        &mir,
        &CodegenOptions {
            emit_main: true,
            emit_tests: false,
            check_leaks: true,
            contract_mode: ContractMode::PubOnly,
            test_filter: None,
            freestanding: false,
            ..Default::default()
        },
    );
    assert_eq!(
        out_pub.status.code(),
        Some(0),
        "PubOnly expected exit 0, got {:?}\nstderr: {}\nC:\n{}",
        out_pub.status.code(),
        String::from_utf8_lossy(&out_pub.stderr),
        emitted_pub.c_source
    );

    // Verify inactive eval_fns are NOT emitted in PubOnly C source, while active ones ARE.
    let active_pub_req = mir
        .fns
        .iter()
        .find(|f| f.name.ends_with("pub_checked::require#0"))
        .unwrap()
        .id;
    let active_pub_inv = mir
        .fns
        .iter()
        .find(|f| f.name == "PubPos::invariant#0")
        .unwrap()
        .id;
    assert!(emitted_pub
        .c_source
        .contains(&emitted_pub.fn_names[&active_pub_req]));
    assert!(emitted_pub
        .c_source
        .contains(&emitted_pub.fn_names[&active_pub_inv]));

    for inactive_suffix in [
        "pub_checked::ensure#0",
        "priv_checked::require#0",
        "priv_checked::ensure#0",
        "pub_onfail::onfail#0",
        "pub_onfail::__old_0",
        "PrivPos::invariant#0",
    ] {
        let fid = mir
            .fns
            .iter()
            .find(|f| f.name.ends_with(inactive_suffix))
            .unwrap_or_else(|| panic!("missing MIR fn {inactive_suffix}"))
            .id;
        let c_name = &emitted_pub.fn_names[&fid];
        assert!(
            !emitted_pub.c_source.contains(c_name),
            "PubOnly unexpectedly emitted inactive contract eval_fn `{inactive_suffix}` ({c_name})"
        );
    }

    // Under PubOnly: pub fn require still traps (101)!
    assert_c11_trap_101(
        "pub_only_trap_pub_require",
        r#"
pub fn pub_req(x: i64) -> i64
contract {
    require x > 0
} {
    return x
}
pub fn main() {
    let _ = pub_req(0)
}
"#,
        ContractMode::PubOnly,
    );

    // Under PubOnly: pub struct ctor invariant still traps (101)!
    assert_c11_trap_101(
        "pub_only_trap_pub_ctor_inv",
        r#"
pub struct PubPos {
    pub x: i64,
    invariant x > 0
}
pub fn main() {
    let _p = PubPos(x: 0)
}
"#,
        ContractMode::PubOnly,
    );

    // Under None: even violated pub fn require and pub struct ctor invariant exit 0,
    // and ZERO contract checks or eval_fns are emitted!
    let none_src = r#"
pub struct PubPos {
    pub x: i64,
    invariant x > 0
}
pub fn pub_req(x: i64) -> i64
contract {
    require x > 0
    ensure  result == x + 1
} {
    return x
}
pub fn main() {
    let _p = PubPos(x: -5)
    let _v = pub_req(-5)
}
"#;
    let none_mir = lower_src("gating_none", none_src);
    let mut interp_none = Interpreter::new(
        none_mir.clone(),
        RuntimeConfig {
            contract_mode: ContractMode::None,
            ..RuntimeConfig::default()
        },
    );
    interp_none
        .run_main()
        .expect("ContractMode::None should skip all contracts");

    let (emitted_none, out_none) = compile_and_run_pedantic(
        "gating_none",
        &none_mir,
        &CodegenOptions {
            emit_main: true,
            emit_tests: false,
            check_leaks: true,
            contract_mode: ContractMode::None,
            test_filter: None,
            freestanding: false,
            ..Default::default()
        },
    );
    assert_eq!(
        out_none.status.code(),
        Some(0),
        "ContractMode::None expected exit 0, got {:?}",
        out_none.status.code()
    );
    assert!(
        !emitted_none.c_source.contains("faro_trap(\"contract\""),
        "ContractMode::None must emit zero contract traps"
    );
    for suffix in [
        "PubPos::invariant#0",
        "pub_req::require#0",
        "pub_req::ensure#0",
    ] {
        let fid = none_mir
            .fns
            .iter()
            .find(|f| f.name.ends_with(suffix))
            .unwrap()
            .id;
        assert!(
            !emitted_none.c_source.contains(&emitted_none.fn_names[&fid]),
            "ContractMode::None unexpectedly emitted {suffix}"
        );
    }
}

#[test]
fn diff_01_ledger_contract_with_devirtualized_clock() {
    let ledger_src = include_str!("../../../spec/examples/valid/01_ledger_contract.faro");
    let src = format!(
        r#"{ledger_src}

struct FakeClock {{
    t: u64,
}}

impl Clock for FakeClock {{
    fn now(self) -> u64 {{
        return self.t
    }}
}}

@test
fn test_ledger_debit_with_fake_clock() {{
    let clk = FakeClock(t: 5555)
    with {{ Clock: clk }} {{
        let mut acc = Account(id: 1, balance: 100, frozen: false, updated_at: 42)
        match debit(inout acc, 30) {{
            Ok(bal) => {{
                assert(bal == 70)
                assert(acc.balance == 70)
                assert(acc.updated_at == 5555)
            }}
            Err(_) => assert(false),
        }}

        match debit(inout acc, 200) {{
            Ok(_) => assert(false),
            Err(LedgerErr.Insufficient) => {{
                assert(acc.balance == 70)
                assert(acc.updated_at == 5555)
            }}
            Err(_) => assert(false),
        }}

        let mut frozen_acc = Account(id: 2, balance: 500, frozen: true, updated_at: 99)
        match debit(inout frozen_acc, 10) {{
            Ok(_) => assert(false),
            Err(LedgerErr.Frozen) => {{
                assert(frozen_acc.balance == 500)
                assert(frozen_acc.updated_at == 99)
            }}
            Err(_) => assert(false),
        }}
    }}
}}
"#
    );

    let mir = lower_src("01_ledger_contract_caps", &src);
    let cap_analysis = analyze_caps(&mir);
    let clock_now_id = mir
        .lookup_cap_op("Clock", "FakeClock", "now")
        .expect("FakeClock.now MIR fn");
    assert_eq!(
        cap_analysis.caps.get("Clock"),
        Some(&CapDispatchMode::Devirtualized {
            impl_type: "FakeClock".to_string(),
            ops: [("now".to_string(), clock_now_id)].into_iter().collect(),
        })
    );

    let mut interp = Interpreter::new(mir.clone(), RuntimeConfig::default());
    let report = interp.run_tests(None);
    assert_eq!(report.failed, 0, "faro-mir failed: {report:?}");
    assert_eq!(report.passed, 1);

    let (emitted, out) = compile_and_run_pedantic(
        "01_ledger_contract_caps",
        &mir,
        &CodegenOptions {
            emit_main: false,
            emit_tests: true,
            check_leaks: true,
            contract_mode: ContractMode::All,
            test_filter: None,
            freestanding: false,
            ..Default::default()
        },
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "01_ledger_contract native C11 failed with {:?}\nstderr:\n{}\nC:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr),
        emitted.c_source
    );

    // Static devirtualization assertions: zero vtable emitted for Clock, direct call to FakeClock.now.
    assert!(
        !emitted.c_source.contains("FaroCapVtable_Clock"),
        "single-impl Clock must be devirtualized without FaroCapVtable_Clock:\n{}",
        emitted.c_source
    );
    let direct_now_name = &emitted.fn_names[&clock_now_id];
    assert!(
        emitted.c_source.contains(&format!("{direct_now_name}(")),
        "expected direct call to FakeClock.now `{direct_now_name}` in C source"
    );
}

#[test]
fn diff_dynamic_capability_polymorphism_and_inout_mutation() {
    let src = r#"
pub enum StepErr {
    Boom,
}

pub cap CounterCap {
    fn tick(inout self, delta: u64) -> u64
    fn read(self) -> u64
}

pub cap Logger {
    fn log(inout self, msg: String) uses [Alloc]
    fn count(self) -> usize
}

pub cap OwnedTag {
    fn tag_count(self) -> usize
}

struct FixedStep {
    base: u64,
}

struct AccumStep {
    cur: u64,
}

impl CounterCap for FixedStep {
    fn tick(inout self, delta: u64) -> u64 {
        return self.base + delta
    }
    fn read(self) -> u64 {
        return self.base
    }
}

impl CounterCap for AccumStep {
    fn tick(inout self, delta: u64) -> u64 {
        self.cur = self.cur + delta
        return self.cur
    }
    fn read(self) -> u64 {
        return self.cur
    }
}

struct MemLogger {
    entries: Vec<String>,
}

struct PrefixLogger {
    prefix: String,
    entries: Vec<String>,
}

impl Logger for MemLogger {
    fn log(inout self, msg: String) uses [Alloc] {
        self.entries.push(msg)
    }
    fn count(self) -> usize {
        return self.entries.len()
    }
}

impl Logger for PrefixLogger {
    fn log(inout self, msg: String) uses [Alloc] {
        let prefixed = String.concat([self.prefix.as_str(), msg.as_str()])
        self.entries.push(prefixed)
    }
    fn count(self) -> usize {
        return self.entries.len()
    }
}

struct HeapTags {
    tags: Vec<String>,
}

impl OwnedTag for HeapTags {
    fn tag_count(self) -> usize {
        return self.tags.len()
    }
}

fn step_and_log(delta: u64, should_fail: bool) -> u64 ! StepErr {
    let v = CounterCap.tick(delta)
    Logger.log("step")
    if should_fail {
        fail StepErr.Boom
    }
    return v
}

fn call_via_closure(f: fn() -> u64 uses [CounterCap]) -> u64 {
    return f()
}

fn run_with_mode(use_accum: bool, should_fail: bool) -> u64 ! StepErr {
    let mut fixed = FixedStep(base: 100)
    let mut accum = AccumStep(cur: 10)
    let mut log_a = MemLogger(entries: Vec.new())

    with { Logger: inout log_a } {
        if use_accum {
            with { CounterCap: inout accum } {
                let first = step_and_log(5, false)?
                assert(first == 15)
                let via_cl = call_via_closure(|| CounterCap.tick(3))
                assert(via_cl == 18)

                let mut inner_log = PrefixLogger(prefix: "p:", entries: Vec.new())
                with { Logger: inout inner_log } {
                    let second = step_and_log(2, should_fail)?
                    assert(second == 20)
                }
                assert(inner_log.entries.len() == 1)
                return CounterCap.read()
            }
        } else {
            with { CounterCap: inout fixed } {
                let v = step_and_log(7, should_fail)?
                return v
            }
        }
    }
}

fn run_owned_early_return(early: bool) -> usize {
    let mut owned = HeapTags(tags: Vec.new())
    owned.tags.push("init")
    owned.tags.push("two")
    with { OwnedTag: owned } {
        if early {
            return OwnedTag.tag_count()
        }
        return OwnedTag.tag_count() + 1
    }
}

@test
fn test_dynamic_poly_inout_nested_and_unwind() {
    // 1. Dynamic dispatch to FixedStep + MemLogger on success path
    let r1 = run_with_mode(false, false)
    match r1 {
        Ok(v) => assert(v == 107),
        Err(_) => assert(false),
    }

    // 2. Dynamic dispatch to AccumStep + MemLogger + PrefixLogger across ? fail unwind:
    //    `inout` mutations on accum & log_a persist even after step_and_log fails!
    let mut accum = AccumStep(cur: 10)
    let mut outer_log = MemLogger(entries: Vec.new())
    with { CounterCap: inout accum, Logger: inout outer_log } {
        let a = step_and_log(4, false)
        assert(a == Ok(14))
        let mut inner = PrefixLogger(prefix: "inner:", entries: Vec.new())
        with { Logger: inout inner } {
            let b = step_and_log(6, true)
            assert(b == Err(StepErr.Boom))
            assert(Logger.count() == 1)
        }
        assert(inner.entries.len() == 1)
        // Restored outer_log after inner shadow popped!
        Logger.log("after")
        assert(Logger.count() == 2)
    }
    assert(accum.cur == 20)
    assert(outer_log.entries.len() == 2)

    // 3. Full run_with_mode unwind + success paths
    match run_with_mode(true, true) {
        Ok(_) => assert(false),
        Err(StepErr.Boom) => {}
    }
    match run_with_mode(true, false) {
        Ok(v) => assert(v == 20),
        Err(_) => assert(false),
    }

    // 4. Owned value cap binding (inout_place == None) dropped on both early return & normal path
    assert(run_owned_early_return(true) == 2)
    assert(run_owned_early_return(false) == 3)
}
"#;

    let mir = lower_src("dynamic_cap_poly", src);
    let analysis = analyze_caps(&mir);
    assert_eq!(
        analysis.caps.get("CounterCap"),
        Some(&CapDispatchMode::Dynamic)
    );
    assert_eq!(analysis.caps.get("Logger"), Some(&CapDispatchMode::Dynamic));

    let mut interp = Interpreter::new(mir.clone(), RuntimeConfig::default());
    let report = interp.run_tests(None);
    assert_eq!(report.failed, 0, "faro-mir failed: {report:?}");
    assert_eq!(report.passed, 1);

    let (emitted, out) = compile_and_run_pedantic(
        "dynamic_cap_poly",
        &mir,
        &CodegenOptions {
            emit_main: false,
            emit_tests: true,
            check_leaks: true,
            contract_mode: ContractMode::All,
            test_filter: None,
            freestanding: false,
            ..Default::default()
        },
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "dynamic_cap_poly native C11 failed with {:?}\nstderr:\n{}\nC:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr),
        emitted.c_source
    );
    assert!(emitted.c_source.contains("FaroCapVtable_CounterCap"));
    assert!(emitted.c_source.contains("FaroCapVtable_Logger"));
}

#[test]
fn diff_phase0b_services_with_capabilities() {
    let s02_src =
        include_str!("../../../bench/phase0b/references/faro/s02_ledger_transfer_atomic.faro");
    let s03_src =
        include_str!("../../../bench/phase0b/references/faro/s03_rate_limiter_clock.faro");
    let s07_src = include_str!("../../../bench/phase0b/references/faro/s07_circuit_breaker.faro");
    let s08_src =
        include_str!("../../../bench/phase0b/references/faro/s08_unique_lease_guard.faro");

    // 1. s02_ledger_transfer_atomic (Clock + old() + ensure + onfail)
    let s02_combined = format!(
        r#"{s02_src}

struct TestClock {{
    t: u64,
}}

impl Clock for TestClock {{
    fn now(self) -> u64 {{
        return self.t
    }}
}}

@test
fn test_s02_transfer() {{
    let clk = TestClock(t: 7777)
    with {{ Clock: clk }} {{
        let mut a1 = Account(id: 1, balance: 200, frozen: false, updated_at: 10)
        let mut a2 = Account(id: 2, balance: 50, frozen: false, updated_at: 20)
        assert(transfer(inout a1, inout a2, 75) == Ok((125, 125)))
        assert(a1.updated_at == 7777)
        assert(a2.updated_at == 7777)
        assert(transfer(inout a1, inout a2, 500) == Err(TransferErr.Insufficient))
        assert(a1.balance == 125)
        assert(a2.balance == 125)
        assert(a1.updated_at == 7777)
    }}
}}
"#
    );
    let s02_mir = lower_src("phase0b_s02", &s02_combined);
    let mut s02_interp = Interpreter::new(s02_mir.clone(), RuntimeConfig::default());
    let s02_rep = s02_interp.run_tests(None);
    assert_eq!(s02_rep.failed, 0, "s02 faro-mir failed: {s02_rep:?}");
    let (s02_emitted, s02_out) = compile_and_run_pedantic(
        "phase0b_s02",
        &s02_mir,
        &CodegenOptions {
            emit_main: false,
            emit_tests: true,
            check_leaks: true,
            contract_mode: ContractMode::All,
            test_filter: None,
            freestanding: false,
            ..Default::default()
        },
    );
    assert_eq!(
        s02_out.status.code(),
        Some(0),
        "s02 C11 failed:\n{}\nC:\n{}",
        String::from_utf8_lossy(&s02_out.stderr),
        s02_emitted.c_source
    );

    // 2. s03_rate_limiter_clock + s07_circuit_breaker + s08_unique_lease_guard
    let s03_combined = format!(
        r#"{s03_src}

struct StepClock {{
    t: u64,
}}

impl Clock for StepClock {{
    fn now(self) -> u64 {{
        return self.t
    }}
}}

@test
fn test_s03_rate_limiter() {{
    let mut clk = StepClock(t: 1000)
    let mut rw = RateWindow(limit: 10, window_ms: 500, window_start: 0, used: 0)
    with {{ Clock: clk }} {{
        rw = match RateWindow.new(10, 500) {{
            Ok(w) => w,
            Err(_) => {{
                assert(false)
                return ()
            }}
        }}
        assert(rw.allow(4) == Ok(6))
        assert(rw.allow(6) == Ok(0))
        assert(rw.allow(1) == Err(RateErr.Exceeded))
        assert(rw.used == 10)
    }}
    clk.t = 1600
    with {{ Clock: clk }} {{
        assert(rw.allow(3) == Ok(7))
        assert(rw.window_start == 1600)
        assert(rw.used == 3)
    }}
}}
"#
    );
    let s03_mir = lower_src("phase0b_s03", &s03_combined);
    let mut s03_interp = Interpreter::new(s03_mir.clone(), RuntimeConfig::default());
    let s03_rep = s03_interp.run_tests(None);
    assert_eq!(s03_rep.failed, 0, "s03 faro-mir failed: {s03_rep:?}");
    let (s03_emitted, s03_out) = compile_and_run_pedantic(
        "phase0b_s03",
        &s03_mir,
        &CodegenOptions {
            emit_main: false,
            emit_tests: true,
            check_leaks: true,
            contract_mode: ContractMode::All,
            test_filter: None,
            freestanding: false,
            ..Default::default()
        },
    );
    assert_eq!(
        s03_out.status.code(),
        Some(0),
        "s03 C11 failed:\n{}\nC:\n{}",
        String::from_utf8_lossy(&s03_out.stderr),
        s03_emitted.c_source
    );

    // 3. s07_circuit_breaker (Clock + fallible Downstream cap + contracts)
    let s07_combined = format!(
        r#"{s07_src}

struct ManualClock {{
    now_ms: u64,
}}

impl Clock for ManualClock {{
    fn now(self) -> u64 {{
        return self.now_ms
    }}
}}

struct FlakyDownstream {{
    fail_next: bool,
    calls: u64,
}}

impl Downstream for FlakyDownstream {{
    fn invoke(inout self, req: u64) -> u64 ! BreakerErr {{
        self.calls = self.calls + 1
        if self.fail_next {{
            fail BreakerErr.CallFailed
        }}
        return req + 10
    }}
}}

@test
fn test_s07_circuit_breaker() {{
    let mut clk = ManualClock(now_ms: 100)
    let mut ds = FlakyDownstream(fail_next: true, calls: 0)
    let mut cb = match CircuitBreaker.new(2, 50) {{
        Ok(c) => c,
        Err(_) => {{
            assert(false)
            return ()
        }}
    }}
    with {{ Clock: clk, Downstream: inout ds }} {{
        assert(cb.call(1) == Err(BreakerErr.CallFailed))
        assert(cb.call(2) == Err(BreakerErr.CallFailed))
        assert(cb.state == BreakerState.Open)
        assert(cb.call(3) == Err(BreakerErr.CircuitOpen))
    }}
    assert(ds.calls == 2)

    clk.now_ms = 160
    ds.fail_next = false
    with {{ Clock: clk, Downstream: inout ds }} {{
        assert(cb.call(5) == Ok(15))
        assert(cb.state == BreakerState.Closed)
        assert(cb.failures == 0)
    }}
    assert(ds.calls == 3)
}}
"#
    );
    let s07_mir = lower_src("phase0b_s07", &s07_combined);
    let mut s07_interp = Interpreter::new(s07_mir.clone(), RuntimeConfig::default());
    let s07_rep = s07_interp.run_tests(None);
    assert_eq!(s07_rep.failed, 0, "s07 faro-mir failed: {s07_rep:?}");
    let (s07_emitted, s07_out) = compile_and_run_pedantic(
        "phase0b_s07",
        &s07_mir,
        &CodegenOptions {
            emit_main: false,
            emit_tests: true,
            check_leaks: true,
            contract_mode: ContractMode::All,
            test_filter: None,
            freestanding: false,
            ..Default::default()
        },
    );
    assert_eq!(
        s07_out.status.code(),
        Some(0),
        "s07 C11 failed:\n{}\nC:\n{}",
        String::from_utf8_lossy(&s07_out.stderr),
        s07_emitted.c_source
    );

    // 4. s08_unique_lease_guard (unique discard() using LeaseLog cap + ? fail unwind!)
    let s08_combined = format!(
        r#"{s08_src}

struct RecLog {{
    released: [u64; 8],
    count: usize,
}}

impl LeaseLog for RecLog {{
    fn record_release(inout self, id: u64) {{
        self.released[self.count] = id
        self.count = self.count + 1
    }}
}}

@test
fn test_s08_unique_lease_guard() {{
    let mut log = RecLog(released: [0; 8], count: 0)
    with {{ LeaseLog: inout log }} {{
        assert(with_two_leases(10, 20, false) == Ok(30))
        assert(with_two_leases(1, 2, true) == Err(LeaseErr.StepFailed))
        assert(with_two_leases(3, 0, false) == Err(LeaseErr.AcquireFailed))
    }}
    assert(log.count == 5)
    assert(log.released[0] == 20)
    assert(log.released[1] == 10)
    assert(log.released[2] == 2)
    assert(log.released[3] == 1)
    assert(log.released[4] == 3)
}}
"#
    );
    let s08_mir = lower_src("phase0b_s08", &s08_combined);
    let mut s08_interp = Interpreter::new(s08_mir.clone(), RuntimeConfig::default());
    let s08_rep = s08_interp.run_tests(None);
    assert_eq!(s08_rep.failed, 0, "s08 faro-mir failed: {s08_rep:?}");
    let (s08_emitted, s08_out) = compile_and_run_pedantic(
        "phase0b_s08",
        &s08_mir,
        &CodegenOptions {
            emit_main: false,
            emit_tests: true,
            check_leaks: true,
            contract_mode: ContractMode::All,
            test_filter: None,
            freestanding: false,
            ..Default::default()
        },
    );
    assert_eq!(
        s08_out.status.code(),
        Some(0),
        "s08 C11 failed:\n{}\nC:\n{}",
        String::from_utf8_lossy(&s08_out.stderr),
        s08_emitted.c_source
    );
}

#[test]
fn diff_builtin_clock_without_impl_and_zero_cap_overhead_for_pure() {
    let src = r#"
pub fn get_time() -> u64 uses [Clock] {
    return Clock.now()
}
"#;
    let mir = lower_src("builtin_clock", src);
    let mut interp = Interpreter::new(mir.clone(), RuntimeConfig::default());
    let outcome = interp.call_fn_by_name("get_time", vec![]).unwrap();
    assert_eq!(
        outcome,
        faro_mir::EvalOutcome::Return(faro_mir::Value::U64(1000))
    );
    let emitted = emit_c11(
        &mir,
        &CodegenOptions {
            emit_main: false,
            emit_tests: false,
            check_leaks: true,
            contract_mode: ContractMode::All,
            test_filter: None,
            freestanding: false,
            ..Default::default()
        },
    )
    .expect("emit_c11 for builtin Clock.now()");
    assert!(
        emitted.c_source.contains("UINT64_C(1000)"),
        "expected built-in Clock.now() fallback in C source:\n{}",
        emitted.c_source
    );
    assert!(
        !emitted.c_source.contains("FaroCapCtx"),
        "built-in Clock.now() without user cap impls should emit zero FaroCapCtx"
    );

    let pure_mir = lower_src(
        "pure_no_caps",
        r#"
pub fn add(a: i64, b: i64) -> i64 {
    return a + b
}
pub fn main() {
    assert(add(2, 3) == 5)
}
"#,
    );
    let pure_emitted = emit_c11(&pure_mir, &CodegenOptions::default()).unwrap();
    assert!(!pure_emitted.c_source.contains("FaroCapCtx"));
    assert!(!pure_emitted.c_source.contains("FaroCapFrame"));
    assert!(!pure_emitted.c_source.contains("FaroCapVtable"));
}

#[test]
fn diff_inout_rc_cap_unused_after_with_dynamic_error_union_widening_and_loop_owned_cap() {
    let src = r#"
pub enum ErrA {
    BadA(i64),
}

pub enum ErrB {
    BadB(String),
}

pub cap Logger {
    fn log(inout self, msg: String) uses [Alloc]
}

struct MemLogger {
    entries: Vec<String>,
}

impl Logger for MemLogger {
    fn log(inout self, msg: String) uses [Alloc] {
        self.entries.push(msg)
    }
}

pub cap Backend {
    fn call(inout self, fail_it: bool) -> u64 ! ErrA | ErrB uses [Alloc]
}

struct ImplA {
    code: i64,
}

struct ImplB {
    tag: String,
}

impl Backend for ImplA {
    fn call(inout self, fail_it: bool) -> u64 ! ErrA | ErrB uses [Alloc] {
        if fail_it {
            fail ErrA.BadA(self.code)
        }
        return 11
    }
}

impl Backend for ImplB {
    fn call(inout self, fail_it: bool) -> u64 ! ErrA | ErrB uses [Alloc] {
        if fail_it {
            fail ErrB.BadB(self.tag)
        }
        return 22
    }
}

pub cap TagBag {
    fn count(self) -> usize
}

struct OwnedBag {
    items: Vec<String>,
}

impl TagBag for OwnedBag {
    fn count(self) -> usize {
        return self.items.len()
    }
}

fn use_unused_after_with(msg: String) {
    // `log` is RC-managed and NEVER referenced after `with` closes!
    // RC analysis must keep `log` live until `PopCap` (never drop right after `PushCap`).
    let mut log = MemLogger(entries: Vec.new())
    with { Logger: inout log } {
        Logger.log(msg)
        Logger.log("second")
    }
}

fn call_backend_propagate(fail_it: bool) -> u64 ! ErrA | ErrB {
    let v = Backend.call(fail_it)?
    return v + 1
}

fn loop_with_owned_cap(n: usize) -> usize {
    let mut i: usize = 0
    let mut total: usize = 0
    while i < n {
        i = i + 1
        let mut bag = OwnedBag(items: Vec.new())
        bag.items.push("x")
        with { TagBag: bag } {
            if i == 2 {
                continue
            }
            total = total + TagBag.count()
            if i == 4 {
                break
            }
        }
    }
    return total
}

@test
fn test_inout_liveness_dynamic_err_widening_and_loop_owned_cap() {
    // (a) RC-managed `inout` cap binding not referenced after `with`
    use_unused_after_with("first")

    // (b) Dynamic fallible cap: ImplA fails only with ErrA, ImplB fails only with ErrB -> widened to ErrA | ErrB
    let mut a = ImplA(code: 42)
    with { Backend: inout a } {
        assert(call_backend_propagate(false) == Ok(12))
        match call_backend_propagate(true) {
            Ok(_) => assert(false),
            Err(ErrA.BadA(c)) => assert(c == 42),
            Err(ErrB.BadB(_)) => assert(false),
        }
    }
    let mut b = ImplB(tag: "oops")
    with { Backend: inout b } {
        assert(call_backend_propagate(false) == Ok(23))
        match call_backend_propagate(true) {
            Ok(_) => assert(false),
            Err(ErrA.BadA(_)) => assert(false),
            Err(ErrB.BadB(s)) => assert(s == "oops"),
        }
    }

    // (c) Owned RC cap binding inside while loop with continue/break
    assert(loop_with_owned_cap(6) == 3)
}
"#;

    let mir = lower_src("inout_live_widening_loop", src);
    let analysis = analyze_caps(&mir);
    assert_eq!(
        analysis.caps.get("Backend"),
        Some(&CapDispatchMode::Dynamic)
    );

    let mut interp = Interpreter::new(mir.clone(), RuntimeConfig::default());
    let report = interp.run_tests(None);
    assert_eq!(report.failed, 0, "faro-mir failed: {report:?}");
    assert_eq!(report.passed, 1);

    let (emitted, out) = compile_and_run_pedantic(
        "inout_live_widening_loop",
        &mir,
        &CodegenOptions {
            emit_main: false,
            emit_tests: true,
            check_leaks: true,
            contract_mode: ContractMode::All,
            test_filter: None,
            freestanding: false,
            ..Default::default()
        },
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "native C11 failed with {:?}\nstderr:\n{}\nC:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr),
        emitted.c_source
    );
}

#[test]
fn diff_take_rc_consumed_in_return_with_ensure_and_u64_above_i64_max_decreases() {
    let pass_src = r#"
pub fn forward_take_str(take s: String) -> String uses [Alloc]
contract {
    require s.len() > 0
    ensure  result.len() == s.len()
    ensure  result == s
} {
    return s
}

fn u64_countdown(start: u64, limit: u64) -> u64
contract {
    require start >= limit
    ensure  result == 3
} {
    let mut rem: u64 = start
    let mut steps: u64 = 0
    while rem > limit
        invariant rem >= limit
        decreases rem - limit
    {
        rem = rem - 1
        steps = steps + 1
    }
    return steps
}

pub fn main() uses [Alloc] {
    let owned = String.concat(["take", "-and-return"])
    let echoed = forward_take_str(owned)
    assert(echoed == "take-and-return")

    // Values above INT64_MAX (9223372036854775807)
    let hi: u64 = 9223372036854775815
    let lo: u64 = 9223372036854775812
    assert(u64_countdown(hi, lo) == 3)

    // Direct u64 > INT64_MAX decreases expression
    let mut big: u64 = 9223372036854775810
    let mut count: u64 = 0
    while big > 9223372036854775808
        decreases big
    {
        big = big - 1
        count = count + 1
    }
    assert(count == 2)
}
"#;

    let mir = lower_src("take_return_and_u64_dec", pass_src);
    let mut interp = Interpreter::new(
        mir.clone(),
        RuntimeConfig {
            contract_mode: ContractMode::All,
            ..RuntimeConfig::default()
        },
    );
    interp
        .run_main()
        .expect("faro-mir run_main should succeed for take_return_and_u64_dec");

    let (emitted, out) = compile_and_run_pedantic(
        "take_return_and_u64_dec",
        &mir,
        &CodegenOptions {
            emit_main: true,
            emit_tests: false,
            check_leaks: true,
            contract_mode: ContractMode::All,
            test_filter: None,
            freestanding: false,
            ..Default::default()
        },
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "C11 failed for take_return_and_u64_dec with {:?}\nstderr:\n{}\nC:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr),
        emitted.c_source
    );

    // Non-decreasing u64 > INT64_MAX loop decreases must trap (exit 101)
    let trap_src = r#"
pub fn main() {
    let mut big: u64 = 9223372036854775810
    let mut iters: u64 = 0
    while iters < 2
        decreases big
    {
        iters = iters + 1
    }
}
"#;
    assert_c11_trap_101(
        "u64_above_i64_max_decreases_trap",
        trap_src,
        ContractMode::All,
    );
}

#[test]
fn tier3_proven_fn_elides_all_runtime_contracts_for_09_verify_find() {
    use std::collections::BTreeSet;

    let find_src = include_str!("../../../spec/examples/valid/09_verify_find.faro");
    let test_src = r#"
@test
fn test_find_proven_elided() {
    let empty: Vec<u32> = Vec.new()
    assert(find(empty.as_slice(), 0) == None)

    let mut xs: Vec<u32> = Vec.new()
    xs.push(10)
    xs.push(20)
    xs.push(30)
    let s = xs.as_slice()
    assert(find(s, 10) == Some(0))
    assert(find(s, 20) == Some(1))
    assert(find(s, 30) == Some(2))
    assert(find(s, 99) == None)
}
"#;
    let checked = check_workspace_detailed(&[
        SourceFile {
            name: "09_verify_find.faro".to_string(),
            content: find_src.to_string(),
        },
        SourceFile {
            name: "find_test.faro".to_string(),
            content: test_src.to_string(),
        },
    ]);
    assert!(
        checked.diagnostics.is_empty(),
        "check diagnostics: {:?}",
        checked.diagnostics
    );
    let mir = lower_workspace(&checked).expect("lower 09_verify_find");
    let find_id = mir.lookup_fn("09_verify_find.faro", "find").expect("find");
    let ensure_id = mir.get_fn(find_id).unwrap().ensures[0].eval_fn;

    // Baseline without proven_fns: ContractMode::All emits contract traps and find::ensure
    let unelided = emit_c11(
        &mir,
        &CodegenOptions {
            emit_main: false,
            emit_tests: true,
            check_leaks: true,
            contract_mode: ContractMode::All,
            test_filter: None,
            freestanding: false,
            proven_fns: BTreeSet::new(),
        },
    )
    .expect("emit_c11 unelided");
    assert!(
        unelided.c_source.contains("faro_trap(\"contract\""),
        "baseline unelided C should contain contract traps"
    );
    assert!(
        unelided.c_source.contains(&unelided.fn_names[&ensure_id]),
        "baseline unelided C should contain find::ensure"
    );

    // Proven elision: zero contract traps, zero find::ensure, zero forall inside find, 0 leaks
    let (elided, out) = compile_and_run_pedantic(
        "tier3_elide_09_verify_find",
        &mir,
        &CodegenOptions {
            emit_main: false,
            emit_tests: true,
            check_leaks: true,
            contract_mode: ContractMode::All,
            test_filter: None,
            freestanding: false,
            proven_fns: BTreeSet::from([find_id]),
        },
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "elided 09_verify_find failed with {:?}\nstderr:\n{}\nC:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr),
        elided.c_source
    );
    assert!(
        !elided.c_source.contains("faro_trap(\"contract\""),
        "elided C must contain ZERO contract traps:\n{}",
        elided.c_source
    );
    assert!(
        !elided.c_source.contains(&elided.fn_names[&ensure_id]),
        "elided C must not emit find::ensure:\n{}",
        elided.c_source
    );
    assert!(
        !elided.c_source.contains("faro_qacc"),
        "elided C must not emit forall quantifier loop inside find:\n{}",
        elided.c_source
    );
}

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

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

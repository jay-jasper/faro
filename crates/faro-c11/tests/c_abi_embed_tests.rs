use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use faro_c11::{
    compile_c11_host_with_lib, compile_c11_static_lib, emit_c_abi_library, CAbiOptions, CcConfig,
};
use faro_check::{check_workspace_detailed, SourceFile};
use faro_mir::{lower_workspace, ContractMode, MirProgram};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempEmbedDir {
    path: PathBuf,
}

impl TempEmbedDir {
    fn new(label: &str) -> Self {
        let pid = std::process::id();
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("faro_c11_embed_{label}_{pid}_{seq}"));
        fs::create_dir_all(&path).expect("create temp embed test dir");
        Self { path }
    }
}

impl Drop for TempEmbedDir {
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

fn pedantic_cc() -> CcConfig {
    let mut cfg = CcConfig::default();
    cfg.flags.push("-Wpedantic".to_string());
    cfg
}

#[test]
fn entry_point_a_ledger_c11_host_embeds_static_library() {
    let src = r#"
@repr(C)
pub struct Account {
    pub id: u64,
    pub balance: u64,
    pub frozen: bool,
    pub updated_at: u64,
}

pub enum LedgerErr {
    Insufficient,
    Frozen,
}

pub fn can_debit(acc: Account, amount: u64) -> bool {
    return !acc.frozen && amount > 0 && acc.balance >= amount
}

pub fn debit(inout acc: Account, amount: u64, now: u64) -> u64 ! LedgerErr
contract {
    require amount > 0
    ensure  result == old(acc.balance) - amount
    ensure  acc.balance == result
    onfail  acc.balance == old(acc.balance)
    onfail  acc.updated_at == old(acc.updated_at)
} {
    if acc.frozen {
        fail LedgerErr.Frozen
    }
    if acc.balance < amount {
        fail LedgerErr.Insufficient
    }
    acc.balance = acc.balance - amount
    acc.updated_at = now
    return acc.balance
}
"#;

    let mir = lower_src("ledger_abi", src);
    let bundle = emit_c_abi_library(
        &mir,
        &CAbiOptions {
            header_guard: "FARO_LEDGER_H".to_string(),
            lib_prefix: "faro_ledger".to_string(),
            contract_mode: ContractMode::PubOnly,
            ..Default::default()
        },
    )
    .expect("emit_c_abi_library");

    assert_eq!(
        bundle.exported_fns,
        vec!["faro_ledger_can_debit", "faro_ledger_debit"]
    );
    assert!(bundle.exported_types.contains(&"Account".to_string()));
    assert!(bundle.exported_types.contains(&"LedgerErr".to_string()));
    assert!(bundle
        .exported_types
        .contains(&"faro_ledger_debit_result".to_string()));

    // Keep build_dir (faro_ledger.c) separate from host_include_dir (ONLY faro_ledger.h)
    // and host_dir (host_app.c) so the host compilation proves zero dependency on faro_rt.h.
    let root = TempEmbedDir::new("ledger_host");
    let lib_build_dir = root.path.join("lib_build");
    let host_include_dir = root.path.join("host_include");
    let host_dir = root.path.join("host");
    fs::create_dir_all(&lib_build_dir).expect("mkdir lib_build");
    fs::create_dir_all(&host_include_dir).expect("mkdir host_include");
    fs::create_dir_all(&host_dir).expect("mkdir host");

    let lib_c_path = lib_build_dir.join("faro_ledger.c");
    let lib_a_path = host_dir.join("libfaro_ledger.a");
    let header_path = host_include_dir.join("faro_ledger.h");
    fs::write(&lib_c_path, &bundle.source_c).expect("write faro_ledger.c");
    fs::write(&header_path, &bundle.header_h).expect("write faro_ledger.h");

    let cfg = pedantic_cc();
    compile_c11_static_lib(&lib_c_path, &lib_a_path, &cfg).unwrap_or_else(|err| {
        panic!(
            "compile_c11_static_lib failed: {err}\n\nsource_c:\n{}",
            bundle.source_c
        )
    });

    let host_c = r#"
#include "faro_ledger.h"
#include <assert.h>
#include <stdio.h>
#include <string.h>

int main(int argc, char **argv) {
    faro_ledger_init();

    Account acc = {
        .id = 42u,
        .balance = 100u,
        .frozen = false,
        .updated_at = 500u
    };

    if (argc > 1 && strcmp(argv[1], "--trap-zero") == 0) {
        (void)faro_ledger_debit(&acc, 0u, 3000u);
        return 0;
    }

    assert(faro_ledger_can_debit(acc, 30u) == true);
    assert(faro_ledger_can_debit(acc, 999u) == false);

    faro_ledger_debit_result res1 = faro_ledger_debit(&acc, 30u, 1000u);
    assert(res1.is_ok == true);
    assert(res1.ok == 70u);
    assert(acc.balance == 70u);
    assert(acc.updated_at == 1000u);

    faro_ledger_debit_result res2 = faro_ledger_debit(&acc, 999u, 2000u);
    assert(res2.is_ok == false);
    assert(res2.err == LedgerErr_Insufficient);
    assert(acc.balance == 70u);
    assert(acc.updated_at == 1000u);

    Account frozen_acc = {
        .id = 99u,
        .balance = 500u,
        .frozen = true,
        .updated_at = 10u
    };
    faro_ledger_debit_result res3 = faro_ledger_debit(&frozen_acc, 10u, 2500u);
    assert(res3.is_ok == false);
    assert(res3.err == LedgerErr_Frozen);
    assert(frozen_acc.balance == 500u);
    assert(frozen_acc.updated_at == 10u);

    faro_ledger_cleanup();
    assert(faro_ledger_live_allocs() == 0);
    return 0;
}
"#;
    let host_c_path = host_dir.join("host_app.c");
    let host_exe_path = host_dir.join("host_app");
    fs::write(&host_c_path, host_c).expect("write host_app.c");

    compile_c11_host_with_lib(
        &host_c_path,
        &host_include_dir,
        &lib_a_path,
        &host_exe_path,
        &cfg,
    )
    .unwrap_or_else(|err| {
        panic!(
            "compile_c11_host_with_lib failed: {err}\n\nheader_h:\n{}",
            bundle.header_h
        )
    });

    let ok_out = Command::new(&host_exe_path).output().expect("run host_app");
    assert!(
        ok_out.status.success(),
        "host_app normal flow failed with {:?}\nstdout:\n{}\nstderr:\n{}",
        ok_out.status.code(),
        String::from_utf8_lossy(&ok_out.stdout),
        String::from_utf8_lossy(&ok_out.stderr)
    );

    let trap_out = Command::new(&host_exe_path)
        .arg("--trap-zero")
        .output()
        .expect("run host_app --trap-zero");
    assert_eq!(
        trap_out.status.code(),
        Some(101),
        "expected exit 101 from `require amount > 0` trap, got {:?}\nstderr: {}",
        trap_out.status.code(),
        String::from_utf8_lossy(&trap_out.stderr)
    );
    let trap_stderr = String::from_utf8_lossy(&trap_out.stderr);
    assert!(
        trap_stderr.contains("faro trap [contract]"),
        "expected contract trap message, got: {trap_stderr}"
    );
}

#[test]
fn entry_point_a_contract_mode_all_and_header_is_self_contained() {
    let src = r#"
@repr(C)
pub struct Account {
    pub id: u64,
    pub balance: u64,
    pub frozen: bool,
    pub updated_at: u64,
}

pub enum LedgerErr {
    Insufficient,
    Frozen,
}

pub fn buggy_debit(inout acc: Account, amount: u64, now: u64) -> u64 ! LedgerErr
contract {
    require amount > 0
    ensure  result == old(acc.balance) - amount
    onfail  acc.balance == old(acc.balance)
    onfail  acc.updated_at == old(acc.updated_at)
} {
    if acc.frozen {
        fail LedgerErr.Frozen
    }
    if acc.balance < amount {
        // Bug: mutates acc.balance before failing, violating `onfail`.
        acc.balance = 0
        acc.updated_at = now
        fail LedgerErr.Insufficient
    }
    acc.balance = acc.balance - amount
    acc.updated_at = now
    return acc.balance
}
"#;

    let mir = lower_src("buggy_ledger", src);
    let bundle = emit_c_abi_library(
        &mir,
        &CAbiOptions {
            header_guard: "BUGGY_LEDGER_H".to_string(),
            lib_prefix: "buggy_ledger".to_string(),
            contract_mode: ContractMode::All,
            ..Default::default()
        },
    )
    .expect("emit_c_abi_library");

    assert!(!bundle.header_h.contains("faro_rt.h"));
    assert!(!bundle.header_h.contains("FaroT_"));
    assert!(bundle.header_h.contains("#ifdef __cplusplus"));
    assert!(bundle.header_h.contains("extern \"C\" {"));

    let root = TempEmbedDir::new("contract_all");
    let lib_c_path = root.path.join("buggy_ledger.c");
    let lib_a_path = root.path.join("libbuggy_ledger.a");
    let include_dir = root.path.join("include");
    fs::create_dir_all(&include_dir).expect("mkdir include");
    let header_path = include_dir.join("buggy_ledger.h");
    fs::write(&lib_c_path, &bundle.source_c).expect("write buggy_ledger.c");
    fs::write(&header_path, &bundle.header_h).expect("write buggy_ledger.h");

    let cfg = pedantic_cc();
    compile_c11_static_lib(&lib_c_path, &lib_a_path, &cfg).expect("build libbuggy_ledger.a");

    let host_c = r#"
#include "buggy_ledger.h"
#include <assert.h>

int main(void) {
    buggy_ledger_init();
    Account acc = { .id = 1u, .balance = 50u, .frozen = false, .updated_at = 10u };
    (void)buggy_ledger_buggy_debit(&acc, 999u, 20u);
    buggy_ledger_cleanup();
    assert(buggy_ledger_live_allocs() == 0);
    return 0;
}
"#;
    let host_c_path = root.path.join("host.c");
    let host_exe_path = root.path.join("host_exe");
    fs::write(&host_c_path, host_c).expect("write host.c");

    compile_c11_host_with_lib(
        &host_c_path,
        &include_dir,
        &lib_a_path,
        &host_exe_path,
        &cfg,
    )
    .expect("compile host");

    let out = Command::new(&host_exe_path).output().expect("run host_exe");
    assert_eq!(
        out.status.code(),
        Some(101),
        "expected exit 101 from `onfail` violation under ContractMode::All, got {:?}\nstderr: {}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("faro trap [contract]"),
        "expected contract trap message, got: {stderr}"
    );
}

#[test]
fn entry_point_a_plain_struct_unit_enum_inout_unit_ok_and_caps() {
    let src = r#"
pub cap Clock {
    fn now(self) -> u64
}

struct FixedClock {
    t: u64,
}

impl Clock for FixedClock {
    fn now(self) -> u64 {
        return self.t
    }
}

pub enum Mode {
    Idle,
    Active,
}

pub enum OpErr {
    Invalid,
}

pub struct PlainCoord {
    pub x: i32,
    pub y: i32,
    pub mode: Mode,
}

pub fn step_coord(inout c: PlainCoord, inout m: Mode, ch: char, now: u64) -> () ! OpErr {
    let clk = FixedClock(t: now)
    with { Clock: clk } {
        if Clock.now() == 0 {
            fail OpErr.Invalid
        }
    }
    if ch == 'X' {
        c.x = c.x + 10
        m = Mode.Active
        c.mode = m
        return ()
    }
    fail OpErr.Invalid
}

pub fn echo_char(ch: char) -> uint32_t_alias_placeholder_test {
    return ch
}
"#;
    // Note: Faro's char type is `char`, mapped to `uint32_t` in C11.
    let src = src.replace("uint32_t_alias_placeholder_test", "char");

    let mir = lower_src("plain_struct_abi", &src);
    let bundle = emit_c_abi_library(
        &mir,
        &CAbiOptions {
            header_guard: "PLAIN_ABI_H".to_string(),
            lib_prefix: "plain_lib".to_string(),
            contract_mode: ContractMode::PubOnly,
            ..Default::default()
        },
    )
    .expect("emit_c_abi_library");

    assert!(!bundle.header_h.contains("faro_rt.h"));
    assert!(!bundle.header_h.contains("FaroT_"));
    assert!(bundle
        .header_h
        .contains("uint32_t plain_lib_echo_char(uint32_t ch);"));

    let root = TempEmbedDir::new("plain_caps");
    let lib_c_path = root.path.join("plain_lib.c");
    let lib_a_path = root.path.join("libplain_lib.a");
    let include_dir = root.path.join("include");
    fs::create_dir_all(&include_dir).expect("mkdir include");
    let header_path = include_dir.join("plain_lib.h");
    fs::write(&lib_c_path, &bundle.source_c).expect("write plain_lib.c");
    fs::write(&header_path, &bundle.header_h).expect("write plain_lib.h");

    let cfg = pedantic_cc();
    compile_c11_static_lib(&lib_c_path, &lib_a_path, &cfg).unwrap_or_else(|err| {
        panic!(
            "compile_c11_static_lib failed: {err}\n\nsource_c:\n{}",
            bundle.source_c
        )
    });

    let host_c = r#"
#include "plain_lib.h"
#include <assert.h>

int main(void) {
    plain_lib_init();

    assert(plain_lib_echo_char((uint32_t)'A') == (uint32_t)'A');

    PlainCoord c = { .x = 5, .y = 9, .mode = Mode_Idle };
    Mode m = Mode_Idle;
    plain_lib_step_coord_result r1 = plain_lib_step_coord(&c, &m, (uint32_t)'X', 42u);
    assert(r1.is_ok == true);
    assert(c.x == 15);
    assert(c.y == 9);
    assert(m == Mode_Active);
    assert(c.mode == Mode_Active);

    plain_lib_step_coord_result r2 = plain_lib_step_coord(&c, &m, (uint32_t)'Y', 0u);
    assert(r2.is_ok == false);
    assert(r2.err == OpErr_Invalid);

    plain_lib_cleanup();
    assert(plain_lib_live_allocs() == 0);
    return 0;
}
"#;
    let host_c_path = root.path.join("host.c");
    let host_exe_path = root.path.join("host_exe");
    fs::write(&host_c_path, host_c).expect("write host.c");

    compile_c11_host_with_lib(
        &host_c_path,
        &include_dir,
        &lib_a_path,
        &host_exe_path,
        &cfg,
    )
    .expect("compile host");

    let out = Command::new(&host_exe_path).output().expect("run host_exe");
    assert!(
        out.status.success(),
        "host_exe failed with {:?}\nstdout:\n{}\nstderr:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn entry_point_a_null_inout_traps_idempotent_init_cleanup_and_param_shadowing() {
    let src = r#"
@repr(C)
pub struct BoxedVal {
    pub x: i64,
}

const HEAP_TAG: String = String.concat(["faro", "-abi-tag"])

pub fn tag_len() -> usize {
    return HEAP_TAG.len()
}

pub fn bump_inout(inout v: BoxedVal, faro_caps: i64, faro_abi_raw: i64) -> i64 {
    v.x = v.x + faro_caps + faro_abi_raw
    return v.x
}
"#;
    let mir = lower_src("null_init_shadow", src);
    let bundle = emit_c_abi_library(
        &mir,
        &CAbiOptions {
            header_guard: "__SHADOW_TEST_H".to_string(),
            lib_prefix: "safe_lib".to_string(),
            contract_mode: ContractMode::PubOnly,
            ..Default::default()
        },
    )
    .expect("emit_c_abi_library");

    assert!(bundle.header_h.contains("#ifndef FARO_H_SHADOW_TEST_H"));
    assert!(bundle.header_h.contains(
        "int64_t safe_lib_bump_inout(BoxedVal *v, int64_t faro_caps, int64_t faro_abi_raw);"
    ));

    let root = TempEmbedDir::new("null_init_shadow");
    let lib_c_path = root.path.join("safe_lib.c");
    let lib_a_path = root.path.join("libsafe_lib.a");
    let include_dir = root.path.join("include");
    fs::create_dir_all(&include_dir).expect("mkdir include");
    let header_path = include_dir.join("safe_lib.h");
    fs::write(&lib_c_path, &bundle.source_c).expect("write safe_lib.c");
    fs::write(&header_path, &bundle.header_h).expect("write safe_lib.h");

    let cfg = pedantic_cc();
    compile_c11_static_lib(&lib_c_path, &lib_a_path, &cfg).unwrap_or_else(|err| {
        panic!(
            "compile_c11_static_lib failed: {err}\n\nsource_c:\n{}",
            bundle.source_c
        )
    });

    let host_c = r#"
#include "safe_lib.h"
#include <assert.h>
#include <stddef.h>
#include <string.h>

int main(int argc, char **argv) {
    /* Calling init twice must be idempotent and never leak heap const/static strings. */
    safe_lib_init();
    safe_lib_init();
    assert(safe_lib_live_allocs() >= 1);
    assert(safe_lib_tag_len() == 12u);

    if (argc > 1 && strcmp(argv[1], "--null-inout") == 0) {
        (void)safe_lib_bump_inout(NULL, 10, 20);
        return 0;
    }

    BoxedVal v = { .x = 5 };
    int64_t res = safe_lib_bump_inout(&v, 10, 20);
    assert(res == 35);
    assert(v.x == 35);

    /* Calling cleanup twice must be idempotent and leave zero live allocations. */
    safe_lib_cleanup();
    safe_lib_cleanup();
    assert(safe_lib_live_allocs() == 0);
    return 0;
}
"#;
    let host_c_path = root.path.join("host.c");
    let host_exe_path = root.path.join("host_exe");
    fs::write(&host_c_path, host_c).expect("write host.c");

    compile_c11_host_with_lib(
        &host_c_path,
        &include_dir,
        &lib_a_path,
        &host_exe_path,
        &cfg,
    )
    .expect("compile host");

    let ok_out = Command::new(&host_exe_path).output().expect("run host_exe");
    assert!(
        ok_out.status.success(),
        "host_exe normal flow failed with {:?}\nstderr:\n{}",
        ok_out.status.code(),
        String::from_utf8_lossy(&ok_out.stderr)
    );

    let null_out = Command::new(&host_exe_path)
        .arg("--null-inout")
        .output()
        .expect("run host_exe --null-inout");
    assert_eq!(
        null_out.status.code(),
        Some(101),
        "expected exit 101 on NULL inout pointer, got {:?}\nstderr: {}",
        null_out.status.code(),
        String::from_utf8_lossy(&null_out.stderr)
    );
    let stderr = String::from_utf8_lossy(&null_out.stderr);
    assert!(
        stderr.contains("faro trap [null]") && stderr.contains("inout parameter v"),
        "expected null inout trap message, got: {stderr}"
    );
}

#[test]
fn entry_point_a_self_referential_and_forward_repr_c_pointer_structs() {
    let src = r#"
@repr(C)
pub struct Alpha {
    pub p: Ptr<Zebra>,
    pub tag: i64,
}

@repr(C)
pub struct Zebra {
    pub code: i64,
}

@repr(C)
pub struct Node {
    pub val: i64,
    pub next: MutPtr<Node>,
}

pub fn node_val(n: Node) -> i64 {
    return n.val
}

pub fn node_next(n: Node) -> MutPtr<Node> {
    return n.next
}

pub fn alpha_ptr(a: Alpha) -> Ptr<Zebra> {
    return a.p
}

pub fn zebra_code(z: Zebra) -> i64 {
    return z.code
}
"#;
    let mir = lower_src("self_ref_fwd_ptrs", src);
    let bundle = emit_c_abi_library(
        &mir,
        &CAbiOptions {
            header_guard: "FWD_PTRS_H".to_string(),
            lib_prefix: "fwd".to_string(),
            contract_mode: ContractMode::PubOnly,
            ..Default::default()
        },
    )
    .expect("emit_c_abi_library");

    assert!(bundle.header_h.contains("typedef struct Alpha Alpha;"));
    assert!(bundle.header_h.contains("typedef struct Node Node;"));
    assert!(bundle.header_h.contains("typedef struct Zebra Zebra;"));
    assert!(bundle.exported_types.contains(&"Alpha".to_string()));
    assert!(bundle.exported_types.contains(&"Node".to_string()));
    assert!(bundle.exported_types.contains(&"Zebra".to_string()));

    let root = TempEmbedDir::new("self_ref_fwd_ptrs");
    let lib_c_path = root.path.join("fwd.c");
    let lib_a_path = root.path.join("libfwd.a");
    let include_dir = root.path.join("include");
    fs::create_dir_all(&include_dir).expect("mkdir include");
    let header_path = include_dir.join("fwd.h");
    fs::write(&lib_c_path, &bundle.source_c).expect("write fwd.c");
    fs::write(&header_path, &bundle.header_h).expect("write fwd.h");

    let cfg = pedantic_cc();
    compile_c11_static_lib(&lib_c_path, &lib_a_path, &cfg).unwrap_or_else(|err| {
        panic!(
            "compile_c11_static_lib failed: {err}\n\nsource_c:\n{}",
            bundle.source_c
        )
    });

    let host_c = r#"
#include "fwd.h"
#include <assert.h>
#include <stddef.h>

int main(void) {
    fwd_init();

    Zebra z = { .code = 77 };
    Alpha a = { .p = &z, .tag = 12 };
    Node n2 = { .val = 200, .next = NULL };
    Node n1 = { .val = 100, .next = &n2 };

    assert(fwd_node_val(n1) == 100);
    assert(fwd_node_next(n1) == &n2);
    assert(fwd_node_next(n1)->val == 200);
    assert(fwd_alpha_ptr(a) == &z);
    assert(fwd_zebra_code(*fwd_alpha_ptr(a)) == 77);

    fwd_cleanup();
    assert(fwd_live_allocs() == 0);
    return 0;
}
"#;
    let host_c_path = root.path.join("host.c");
    let host_exe_path = root.path.join("host_exe");
    fs::write(&host_c_path, host_c).expect("write host.c");

    compile_c11_host_with_lib(
        &host_c_path,
        &include_dir,
        &lib_a_path,
        &host_exe_path,
        &cfg,
    )
    .unwrap_or_else(|err| {
        panic!(
            "compile_c11_host_with_lib failed: {err}\n\nheader_h:\n{}",
            bundle.header_h
        )
    });

    let out = Command::new(&host_exe_path).output().expect("run host_exe");
    assert!(
        out.status.success(),
        "host_exe failed with {:?}\nstderr:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
}

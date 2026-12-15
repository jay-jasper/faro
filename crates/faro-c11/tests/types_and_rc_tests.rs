use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use faro_c11::rc::{analyze_program_rc, RcOp};
use faro_c11::types::{CTypeRegistry, RcKind};
use faro_c11::{compile_c11_exe, write_runtime_files, CcConfig};
use faro_check::{check_workspace_detailed, SourceFile};
use faro_mir::lower_workspace;
use faro_types::ty::{PrimTy, Ty};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempTestDir {
    path: PathBuf,
}

impl TempTestDir {
    fn new(label: &str) -> Self {
        let pid = std::process::id();
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("faro_c11_types_{label}_{pid}_{seq}"));
        fs::create_dir_all(&path).expect("create unique temp test dir");
        Self { path }
    }
}

impl Drop for TempTestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn compile_and_run(label: &str, c_code: &str) -> Output {
    let dir = TempTestDir::new(label);
    write_runtime_files(&dir.path).expect("write runtime files");
    let c_path = dir.path.join("driver.c");
    let exe_path = dir.path.join("driver_exe");
    fs::write(&c_path, c_code).expect("write C test driver");

    compile_c11_exe(&c_path, &exe_path, &CcConfig::default()).unwrap_or_else(|err| {
        panic!("compile_c11_exe failed for {label}: {err}\n\nC source:\n{c_code}")
    });

    Command::new(&exe_path)
        .output()
        .unwrap_or_else(|err| panic!("failed to run {label}: {err}"))
}

fn lower_faro(name: &str, src: &str) -> faro_mir::MirProgram {
    let checked = check_workspace_detailed(&[SourceFile {
        name: name.to_string(),
        content: src.to_string(),
    }]);
    assert!(
        checked.diagnostics.is_empty(),
        "check diagnostics for {name}: {:?}",
        checked.diagnostics
    );
    lower_workspace(&checked)
        .unwrap_or_else(|err| panic!("lower_workspace failed for {name}: {err}"))
}

#[test]
fn compiles_emitted_decls_for_ledger_and_view_lexer_examples() {
    let ledger_src = include_str!("../../../spec/examples/valid/01_ledger_contract.faro");
    let ledger_mir = lower_faro("01_ledger_contract.faro", ledger_src);
    let ledger_reg = CTypeRegistry::from_program(&ledger_mir).expect("ledger CTypeRegistry");
    let ledger_decls = ledger_reg.emit_decls();

    // Ledger types are pure Copy: no generated dup/drop helpers.
    assert!(!ledger_decls.contains("faro_dup_"));
    assert!(!ledger_decls.contains("faro_drop_"));

    let ledger_c = format!(
        r#"
#include "faro_rt.h"
#include <assert.h>

{ledger_decls}

int main(void) {{
    faro_rt_reset_stats();
    FaroT_Account acc = {{ .id = 1u, .balance = 500u, .frozen = false, .updated_at = 10u }};
    FaroT_LedgerErr err = FaroT_LedgerErr_V_Insufficient;
    assert(acc.balance == 500u);
    assert(err == FaroT_LedgerErr_V_Insufficient);
    assert(faro_rt_live_allocs() == 0);
    return 0;
}}
"#
    );
    let out = compile_and_run("01_ledger_contract", &ledger_c);
    assert!(
        out.status.success(),
        "ledger C11 driver failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let lexer_src = include_str!("../../../spec/examples/valid/02_view_lexer.faro");
    let lexer_mir = lower_faro("02_view_lexer.faro", lexer_src);
    let mut lexer_reg = CTypeRegistry::from_program(&lexer_mir).expect("lexer CTypeRegistry");
    let opt_word_c = lexer_reg.c_type(&Ty::Named {
        name: "Option".into(),
        args: vec![Ty::Named {
            name: "Word".into(),
            args: vec![],
        }],
    });
    let pair_c = lexer_reg.c_type(&Ty::Tuple(vec![
        Ty::Named {
            name: "Option".into(),
            args: vec![Ty::Named {
                name: "Word".into(),
                args: vec![],
            }],
        },
        Ty::Named {
            name: "Option".into(),
            args: vec![Ty::Named {
                name: "Word".into(),
                args: vec![],
            }],
        },
    ]));
    let lexer_decls = lexer_reg.emit_decls();

    let lexer_c = format!(
        r#"
#include "faro_rt.h"
#include <assert.h>

{lexer_decls}

int main(void) {{
    faro_rt_reset_stats();
    FaroT_Word w = {{ .text = faro_str_from_bytes("hello", 5) }};
    assert(faro_rt_live_allocs() == 1);

    {opt_word_c} opt_w = {{ .is_some = true, .value = w }};
    {opt_word_c} none_w = {{ .is_some = false }};
    {pair_c} pair = {{ .f0 = faro_dup_{opt_word_c}(opt_w), .f1 = none_w }};
    {pair_c} pair2 = faro_dup_{pair_c}(pair);

    faro_drop_{opt_word_c}(opt_w);
    faro_drop_{opt_word_c}(none_w);
    faro_drop_{pair_c}(pair);
    faro_drop_{pair_c}(pair2);

    assert(faro_rt_live_allocs() == 0);
    return 0;
}}
"#
    );
    let out = compile_and_run("02_view_lexer", &lexer_c);
    assert!(
        out.status.success(),
        "lexer C11 driver failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn verifies_repr_c_layout_and_composite_rc_helpers_end_to_end() {
    let faro_src = r#"
@repr(C)
pub struct Header {
    pub magic: u32,
    pub len: u64,
}

pub enum Event {
    Empty,
    Msg(String),
    Pair(i64, String),
}

pub struct Packet {
    pub hdr: Header,
    pub label: String,
    pub items: Vec<i64>,
    pub opt: Option<String>,
    pub meta: (i64, String),
}

pub fn make_event(ok: bool) -> String ! Event uses [Alloc] {
    if ok {
        return "done"
    }
    fail Event.Msg("oops")
}

pub fn use_all(p: Packet) -> bool uses [Alloc] {
    let r = make_event(true)
    return p.hdr.magic == 1 && r == Ok("done")
}
"#;

    let mir = lower_faro("custom_types.faro", faro_src);
    let mut reg = CTypeRegistry::from_program(&mir).expect("custom CTypeRegistry");

    let header_ty = Ty::Named {
        name: "Header".into(),
        args: vec![],
    };
    let packet_ty = Ty::Named {
        name: "Packet".into(),
        args: vec![],
    };
    let event_ty = Ty::Named {
        name: "Event".into(),
        args: vec![],
    };
    let opt_str_ty = Ty::Named {
        name: "Option".into(),
        args: vec![Ty::Prim(PrimTy::String)],
    };
    let res_ty = Ty::Named {
        name: "Result".into(),
        args: vec![Ty::Prim(PrimTy::String), event_ty.clone()],
    };
    let tuple_ty = Ty::Tuple(vec![Ty::Prim(PrimTy::I64), Ty::Prim(PrimTy::String)]);

    assert_eq!(reg.rc_kind(&header_ty), RcKind::Copy);
    assert_eq!(reg.rc_kind(&packet_ty), RcKind::Composite);
    assert_eq!(reg.rc_kind(&event_ty), RcKind::Composite);
    assert_eq!(reg.rc_kind(&opt_str_ty), RcKind::Composite);
    assert_eq!(reg.rc_kind(&res_ty), RcKind::Composite);
    assert_eq!(reg.rc_kind(&tuple_ty), RcKind::Composite);

    let header_c = reg.c_type(&header_ty);
    let packet_c = reg.c_type(&packet_ty);
    let event_c = reg.c_type(&event_ty);
    let opt_str_c = reg.c_type(&opt_str_ty);
    let res_c = reg.c_type(&res_ty);
    let tuple_c = reg.c_type(&tuple_ty);
    assert_eq!(header_c, "Header");

    let decls = reg.emit_decls();

    let c_driver = format!(
        r#"
#include "faro_rt.h"
#include <assert.h>
#include <stddef.h>

{decls}

_Static_assert(offsetof(Header, magic) == 0, "magic offset");
_Static_assert(offsetof(Header, len) == 8, "len offset");
_Static_assert(sizeof(Header) == 16, "Header size");

int main(void) {{
    faro_rt_reset_stats();
    assert(faro_rt_live_allocs() == 0);

    Header hdr = {{ .magic = 0xCAFEu, .len = 42u }};
    assert(offsetof(Header, magic) == 0);
    assert(offsetof(Header, len) == 8);
    assert(sizeof(Header) == 16);

    FaroElemOps i64_ops = {{ .elem_size = sizeof(int64_t), .dup_elem = NULL, .drop_elem = NULL, .eq_elem = NULL, .hash_elem = NULL }};
    FaroVec vec = faro_vec_new(i64_ops);
    int64_t v1 = 10;
    int64_t v2 = 20;
    faro_vec_push(&vec, &v1);
    faro_vec_push(&vec, &v2);

    {opt_str_c} opt_some = {{ .is_some = true, .value = faro_str_from_bytes("opt", 3) }};
    {tuple_c} meta = {{ .f0 = 7, .f1 = faro_str_from_bytes("meta", 4) }};

    {packet_c} pkt = {{
        .hdr = hdr,
        .label = faro_str_from_bytes("pkt", 3),
        .items = vec,
        .opt = opt_some,
        .meta = meta
    }};

    {packet_c} pkt_dup = faro_dup_{packet_c}(pkt);
    assert(pkt_dup.hdr.magic == 0xCAFEu);
    assert(faro_vec_len(pkt_dup.items) == 2u);

    {event_c} ev_empty = {{ .tag = {event_c}_TAG_Empty }};
    {event_c} ev_msg = {{ .tag = {event_c}_TAG_Msg }};
    ev_msg.u.Msg.f0 = faro_str_from_bytes("hello", 5);
    {event_c} ev_pair = {{ .tag = {event_c}_TAG_Pair }};
    ev_pair.u.Pair.f0 = 99;
    ev_pair.u.Pair.f1 = faro_str_from_bytes("world", 5);

    {event_c} ev_empty2 = faro_dup_{event_c}(ev_empty);
    {event_c} ev_msg2 = faro_dup_{event_c}(ev_msg);
    {event_c} ev_pair2 = faro_dup_{event_c}(ev_pair);

    {res_c} r_ok = {{ .is_ok = true }};
    r_ok.u.ok = faro_str_from_bytes("success", 7);
    {res_c} r_err = {{ .is_ok = false }};
    r_err.u.err = faro_dup_{event_c}(ev_pair);

    {res_c} r_ok2 = faro_dup_{res_c}(r_ok);
    {res_c} r_err2 = faro_dup_{res_c}(r_err);

    faro_drop_{res_c}(r_ok);
    faro_drop_{res_c}(r_ok2);
    faro_drop_{res_c}(r_err);
    faro_drop_{res_c}(r_err2);

    faro_drop_{event_c}(ev_empty);
    faro_drop_{event_c}(ev_empty2);
    faro_drop_{event_c}(ev_msg);
    faro_drop_{event_c}(ev_msg2);
    faro_drop_{event_c}(ev_pair);
    faro_drop_{event_c}(ev_pair2);

    faro_drop_{packet_c}(pkt);
    faro_drop_{packet_c}(pkt_dup);

    assert(faro_rt_live_allocs() == 0);
    return 0;
}}
"#
    );

    let out = compile_and_run("custom_types_and_rc", &c_driver);
    assert!(
        out.status.success(),
        "custom types C11 driver failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn compiles_nested_ref_const_pointers_with_pedantic_c11() {
    let mut reg = CTypeRegistry::new();
    let nested_ref = Ty::Named {
        name: "Ref".into(),
        args: vec![Ty::Named {
            name: "Ref".into(),
            args: vec![Ty::Prim(PrimTy::I64)],
        }],
    };
    let c_ty = reg.c_type(&nested_ref);
    assert_eq!(c_ty, "int64_t const * const *");

    let c_code = format!(
        r#"
#include "faro_rt.h"
#include <assert.h>

int main(void) {{
    int64_t val = 123;
    int64_t const *p1 = &val;
    {c_ty} p2 = &p1;
    assert(**p2 == 123);
    return 0;
}}
"#
    );

    let dir = TempTestDir::new("nested_ref_pedantic");
    write_runtime_files(&dir.path).expect("write runtime files");
    let c_path = dir.path.join("driver.c");
    let exe_path = dir.path.join("driver_exe");
    fs::write(&c_path, &c_code).expect("write C test driver");

    let mut cfg = CcConfig::default();
    cfg.flags.push("-Wpedantic".to_string());
    compile_c11_exe(&c_path, &exe_path, &cfg)
        .unwrap_or_else(|err| panic!("compile_c11_exe (-Wpedantic) failed: {err}"));

    let out = Command::new(&exe_path).output().expect("run driver");
    assert!(out.status.success());
}

#[test]
fn pure_non_alloc_examples_have_zero_rc_ops() {
    let ledger_mir = lower_faro(
        "01_ledger_contract.faro",
        include_str!("../../../spec/examples/valid/01_ledger_contract.faro"),
    );
    let ledger_reg = CTypeRegistry::from_program(&ledger_mir).expect("CTypeRegistry");
    let ledger_plans = analyze_program_rc(&ledger_mir, &ledger_reg);
    assert_eq!(ledger_plans.len(), ledger_mir.fns.len());
    for func in &ledger_mir.fns {
        let plan = &ledger_plans[&func.id];
        assert!(
            plan.managed_locals.is_empty(),
            "01_ledger_contract fn `{}` unexpectedly had managed locals: {:?}",
            func.name,
            plan.managed_locals
        );
        assert!(plan.blocks.is_empty());
        assert_eq!(plan.total_rc_ops, 0);
    }

    let find_mir = lower_faro(
        "09_verify_find.faro",
        include_str!("../../../spec/examples/valid/09_verify_find.faro"),
    );
    let find_reg = CTypeRegistry::from_program(&find_mir).expect("CTypeRegistry");
    let find_plans = analyze_program_rc(&find_mir, &find_reg);
    assert_eq!(find_plans.len(), find_mir.fns.len());
    for func in &find_mir.fns {
        let plan = &find_plans[&func.id];
        // No function in `09_verify_find.faro` emits any `Dup` (pure Copy code + single-use
        // `forall` predicate closures, which are borrowed by `forall` and dropped on edge).
        let dup_count: usize = plan
            .blocks
            .values()
            .map(|b| {
                b.before_stmt
                    .values()
                    .flatten()
                    .chain(b.after_stmt.values().flatten())
                    .chain(b.before_term.iter())
                    .filter(|op| matches!(op, RcOp::Dup(_)))
                    .count()
                    + usize::from(b.dup_return_value)
            })
            .sum();
        assert_eq!(
            dup_count, 0,
            "09_verify_find fn `{}` expected 0 Dups, got {plan:#?}",
            func.name
        );
        // Any non-closure function without `forall` predicate temps has 0 RC ops.
        if plan.managed_locals.is_empty() {
            assert_eq!(plan.total_rc_ops, 0);
        }
    }
}

#[test]
fn perceus_rc_plans_for_real_faro_string_and_vec_functions() {
    let src = r#"
pub fn single_return(cond: bool) -> String uses [Alloc] {
    let s: String = "hello"
    if cond {
        return s
    }
    return "fallback"
}

pub fn multi_use_pair() -> (String, String) uses [Alloc] {
    let s: String = "shared"
    return (s, s)
}

pub fn param_modes(take t: String, b: String, inout io: Vec<i64>) -> i64 uses [Alloc] {
    return 42
}

pub fn vec_single_use(flag: bool) -> Vec<i64> uses [Alloc] {
    let mut v: Vec<i64> = Vec.new()
    if flag {
        return v
    }
    return Vec.new()
}

pub fn borrow_len(s: String) -> usize {
    return s.len()
}

pub fn borrow_twice_caller() -> usize uses [Alloc] {
    let s: String = "hello"
    let a = borrow_len(s)
    let b = borrow_len(s)
    return a + b
}

pub fn clone_from_borrow(b: String) -> String uses [Alloc] {
    return b
}

pub struct MsgBox {
    pub label: String,
}

pub fn take_str_helper(take s: String) -> usize uses [Alloc] {
    return s.len()
}

pub fn take_field_from_take(take p: MsgBox) -> usize uses [Alloc] {
    return take_str_helper(p.label)
}

pub fn take_field_from_borrow(p: MsgBox) -> usize uses [Alloc] {
    return take_str_helper(p.label)
}

pub fn pair_from_field(take p: MsgBox) -> (String, String) uses [Alloc] {
    return (p.label, "ok")
}
"#;

    let mir = lower_faro("rc_real.faro", src);
    let reg = CTypeRegistry::from_program(&mir).expect("CTypeRegistry");
    let plans = analyze_program_rc(&mir, &reg);

    // 1. single_return: `s` is returned in then-branch (0 Dup, 0 Drop) and edge-dropped on else-branch.
    let single_id = mir.pub_fn_by_name["single_return"];
    let single_fn = &mir.fns[single_id.0];
    let single_plan = &plans[&single_id];
    let s_local = single_fn
        .locals
        .iter()
        .find(|l| l.name.as_deref() == Some("s"))
        .expect("s local")
        .id;
    assert!(single_plan.managed_locals.contains(&s_local));
    assert!(
        !single_plan.blocks.values().any(|b| b
            .before_stmt
            .values()
            .flatten()
            .any(|op| matches!(op, RcOp::Dup(_)))
            || b.before_term.iter().any(|op| matches!(op, RcOp::Dup(_)))),
        "single_return should emit 0 Dups, got: {single_plan:#?}"
    );
    let has_edge_drop_of_s = single_plan
        .blocks
        .values()
        .any(|b| b.edge_drops.values().any(|ds| ds.contains(&s_local)));
    assert!(
        has_edge_drop_of_s,
        "single_return should edge-drop `s` on the else branch, got: {single_plan:#?}\nMIR:\n{single_fn}"
    );

    // 2. multi_use_pair: `(s, s)` emits exactly 1 Dup(s) before first use and moves last use.
    let pair_id = mir.pub_fn_by_name["multi_use_pair"];
    let pair_fn = &mir.fns[pair_id.0];
    let pair_plan = &plans[&pair_id];
    let pair_s = pair_fn
        .locals
        .iter()
        .find(|l| l.name.as_deref() == Some("s"))
        .expect("s local")
        .id;
    let dup_s_count: usize = pair_plan
        .blocks
        .values()
        .map(|b| {
            b.before_stmt
                .values()
                .flatten()
                .chain(b.before_term.iter())
                .filter(|op| **op == RcOp::Dup(pair_s))
                .count()
        })
        .sum();
    assert_eq!(
        dup_s_count, 1,
        "multi_use_pair should emit exactly 1 Dup(s), got: {pair_plan:#?}\nMIR:\n{pair_fn}"
    );
    let drop_count: usize = pair_plan
        .blocks
        .values()
        .map(|b| {
            b.before_stmt
                .values()
                .flatten()
                .chain(b.after_stmt.values().flatten())
                .chain(b.before_term.iter())
                .filter(|op| matches!(op, RcOp::Drop(_)))
                .count()
                + b.edge_drops.values().map(Vec::len).sum::<usize>()
        })
        .sum();
    assert_eq!(
        drop_count, 0,
        "multi_use_pair transfers tuple to return with 0 drops, got: {pair_plan:#?}\nMIR:\n{pair_fn}"
    );

    // 3. param_modes: `take t` is in managed_locals and dropped; `borrow b` and `inout io` are NOT.
    let pm_id = mir.pub_fn_by_name["param_modes"];
    let pm_fn = &mir.fns[pm_id.0];
    let pm_plan = &plans[&pm_id];
    let t_local = pm_fn.params[0].local;
    let b_local = pm_fn.params[1].local;
    let io_local = pm_fn.params[2].local;
    assert!(pm_plan.managed_locals.contains(&t_local));
    assert!(!pm_plan.managed_locals.contains(&b_local));
    assert!(!pm_plan.managed_locals.contains(&io_local));
    assert_eq!(pm_plan.total_rc_ops, 1);
    assert_eq!(
        pm_plan.blocks[&pm_fn.entry_block()].before_term,
        vec![RcOp::Drop(t_local)]
    );

    // 4. vec_single_use: `v: Vec<i64>` is managed, 0 Dups, and edge-dropped on else branch.
    let vec_id = mir.pub_fn_by_name["vec_single_use"];
    let vec_fn = &mir.fns[vec_id.0];
    let vec_plan = &plans[&vec_id];
    let v_local = vec_fn
        .locals
        .iter()
        .find(|l| l.name.as_deref() == Some("v"))
        .expect("v local")
        .id;
    assert!(vec_plan.managed_locals.contains(&v_local));
    let vec_has_edge_drop = vec_plan
        .blocks
        .values()
        .any(|b| b.edge_drops.values().any(|ds| ds.contains(&v_local)));
    assert!(
        vec_has_edge_drop,
        "vec_single_use should edge-drop `v` on the else branch, got: {vec_plan:#?}\nMIR:\n{vec_fn}"
    );

    // 5. borrow_twice_caller: `borrow_len` borrows `s`, so 0 Dups on `s` and 1 Drop when `s` dies.
    let bt_id = mir.pub_fn_by_name["borrow_twice_caller"];
    let bt_fn = &mir.fns[bt_id.0];
    let bt_plan = &plans[&bt_id];
    let bt_s = bt_fn
        .locals
        .iter()
        .find(|l| l.name.as_deref() == Some("s"))
        .expect("s local")
        .id;
    let bt_dups: usize = bt_plan
        .blocks
        .values()
        .map(|b| {
            b.before_stmt
                .values()
                .flatten()
                .chain(b.after_stmt.values().flatten())
                .chain(b.before_term.iter())
                .filter(|op| **op == RcOp::Dup(bt_s))
                .count()
        })
        .sum();
    assert_eq!(bt_dups, 0, "borrow calls must not Dup `s`: {bt_plan:#?}");
    let bt_drops: usize = bt_plan
        .blocks
        .values()
        .map(|b| {
            b.before_stmt
                .values()
                .flatten()
                .chain(b.after_stmt.values().flatten())
                .chain(b.before_term.iter())
                .filter(|op| **op == RcOp::Drop(bt_s))
                .count()
                + b.edge_drops
                    .values()
                    .flatten()
                    .filter(|l| **l == bt_s)
                    .count()
                + b.after_term_drops.iter().filter(|l| **l == bt_s).count()
        })
        .sum();
    assert_eq!(
        bt_drops, 1,
        "caller must drop `s` once after last borrow call: {bt_plan:#?}\nMIR:\n{bt_fn}"
    );

    // 6. clone_from_borrow: `borrow b` returned -> emits Dup(b) and 0 Drops of `b`.
    let cfb_id = mir.pub_fn_by_name["clone_from_borrow"];
    let cfb_fn = &mir.fns[cfb_id.0];
    let cfb_plan = &plans[&cfb_id];
    let cfb_b = cfb_fn.params[0].local;
    assert!(!cfb_plan.managed_locals.contains(&cfb_b));
    let cfb_dup_b: usize = cfb_plan
        .blocks
        .values()
        .map(|b| {
            b.before_stmt
                .values()
                .flatten()
                .chain(b.before_term.iter())
                .filter(|op| **op == RcOp::Dup(cfb_b))
                .count()
        })
        .sum();
    assert_eq!(
        cfb_dup_b, 1,
        "returning a borrow param must Dup it once: {cfb_plan:#?}\nMIR:\n{cfb_fn}"
    );

    // 7. Projected RC places lowered from Faro: `take_field_from_take`, `take_field_from_borrow`,
    // and `pair_from_field` all emit `DupPlace(p.label)`; only `take` drops `p`.
    for (fn_name, expect_drop_p) in [
        ("take_field_from_take", true),
        ("take_field_from_borrow", false),
        ("pair_from_field", true),
    ] {
        let fid = mir.pub_fn_by_name[fn_name];
        let ffn = &mir.fns[fid.0];
        let fplan = &plans[&fid];
        let p_id = ffn.params[0].local;
        let dup_place_count: usize = fplan
            .blocks
            .values()
            .map(|b| {
                b.before_stmt
                    .values()
                    .flatten()
                    .chain(b.before_term.iter())
                    .filter(|op| matches!(op, RcOp::DupPlace(pl) if pl.local == p_id && !pl.projections.is_empty()))
                    .count()
            })
            .sum();
        assert_eq!(
            dup_place_count, 1,
            "{fn_name} should emit exactly 1 DupPlace(p.label): {fplan:#?}\nMIR:\n{ffn}"
        );
        let drops_p: usize = fplan
            .blocks
            .values()
            .map(|b| {
                b.before_stmt
                    .values()
                    .flatten()
                    .chain(b.after_stmt.values().flatten())
                    .chain(b.before_term.iter())
                    .filter(|op| **op == RcOp::Drop(p_id))
                    .count()
                    + b.edge_drops
                        .values()
                        .flatten()
                        .filter(|l| **l == p_id)
                        .count()
                    + b.after_term_drops.iter().filter(|l| **l == p_id).count()
            })
            .sum();
        assert_eq!(
            drops_p,
            usize::from(expect_drop_p),
            "{fn_name} drop count mismatch for `p`: {fplan:#?}\nMIR:\n{ffn}"
        );
    }
}

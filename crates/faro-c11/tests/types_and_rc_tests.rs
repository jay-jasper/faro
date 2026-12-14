use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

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

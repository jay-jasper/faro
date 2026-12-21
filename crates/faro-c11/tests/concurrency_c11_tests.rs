use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use faro_c11::{compile_c11_exe, emit_c11, write_runtime_files, CcConfig, CodegenOptions};
use faro_check::{check_workspace_detailed, SourceFile};
use faro_mir::{lower_workspace, ContractMode, Interpreter, RuntimeConfig};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempTestDir {
    path: PathBuf,
}

impl TempTestDir {
    fn new(label: &str) -> Self {
        let pid = std::process::id();
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("faro_c11_conc_{label}_{pid}_{seq}"));
        fs::create_dir_all(&path).expect("create unique temp test dir");
        Self { path }
    }
}

impl Drop for TempTestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn pedantic_cc() -> CcConfig {
    let mut cfg = CcConfig::default();
    cfg.flags.push("-Wpedantic".to_string());
    cfg
}

fn compile_and_run(label: &str, c_code: &str) -> Output {
    let dir = TempTestDir::new(label);
    write_runtime_files(&dir.path).expect("write runtime files");
    let c_path = dir.path.join("driver.c");
    let exe_path = dir.path.join("driver_exe");
    fs::write(&c_path, c_code).expect("write C concurrency test driver");

    compile_c11_exe(&c_path, &exe_path, &pedantic_cc())
        .unwrap_or_else(|err| panic!("compile_c11_exe failed for {label}: {err}"));

    Command::new(&exe_path)
        .output()
        .unwrap_or_else(|err| panic!("failed to run {label}: {err}"))
}

#[test]
fn reactor_kqueue_epoll_pipe_and_owned_buffer_io() {
    let c_code = r#"
#if defined(__APPLE__)
#ifndef _DARWIN_C_SOURCE
#define _DARWIN_C_SOURCE 1
#endif
#elif defined(__linux__)
#ifndef _POSIX_C_SOURCE
#define _POSIX_C_SOURCE 200809L
#endif
#endif

#include "faro_rt.h"
#include <assert.h>
#include <stdint.h>
#include <string.h>
#include <unistd.h>

int main(void) {
    faro_rt_reset_stats();
    assert(faro_rt_live_allocs() == 0);

    int fds[2] = { -1, -1 };
    assert(pipe(fds) == 0);

    FaroReactor *r = faro_reactor_new();
    assert(r != NULL);
    assert(faro_reactor_wait_readable(r, -1, 0) == -1);
    assert(faro_reactor_wait_readable(r, fds[0], 0) == 0);

    const char *msg = "hello faro";
    size_t msg_len = strlen(msg);
    FaroElemOps u8_ops = { sizeof(uint8_t), NULL, NULL, NULL, NULL, NULL };
    FaroVec write_vec = faro_vec_new(u8_ops);
    for (size_t i = 0u; i < msg_len; i += 1u) {
        uint8_t b = (uint8_t)msg[i];
        faro_vec_push(&write_vec, &b);
    }

    /* Consumes and drops write_vec. */
    size_t written = faro_io_write_owned(fds[1], write_vec);
    assert(written == msg_len);

    assert(faro_reactor_wait_readable(r, fds[0], 1000) == 1);

    FaroVec read_vec = faro_vec_new(u8_ops);
    size_t nread = faro_io_read_owned(fds[0], &read_vec, 64u);
    assert(nread == msg_len);
    assert(faro_vec_len(read_vec) == msg_len);
    FaroSlice slice = faro_vec_as_slice(read_vec);
    assert(memcmp(slice.ptr, msg, msg_len) == 0);

    /* Pipe is drained again. */
    assert(faro_reactor_wait_readable(r, fds[0], 0) == 0);

    /* Closing write end signals EOF readability and reads 0 bytes. */
    assert(close(fds[1]) == 0);
    assert(faro_reactor_wait_readable(r, fds[0], 1000) == 1);
    assert(faro_io_read_owned(fds[0], &read_vec, 64u) == 0u);
    assert(close(fds[0]) == 0);

    faro_vec_drop(read_vec);
    faro_reactor_drop(r);
    assert(faro_rt_live_allocs() == 0);
    return 0;
}
"#;

    let out = compile_and_run("reactor_pipe_io", c_code);
    assert!(
        out.status.success(),
        "reactor_kqueue_epoll_pipe_and_owned_buffer_io failed (status {:?}):\nstdout: {}\nstderr: {}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn task_scope_cooperative_and_parallel_pthreads_with_mt_rc_zero_leaks() {
    let c_code = r#"
#include "faro_rt.h"
#include <assert.h>
#include <stdatomic.h>
#include <stdint.h>
#include <string.h>

typedef struct SharedCapture {
    _Atomic uint64_t *counter;
    FaroStr label;
    uint64_t weight;
} SharedCapture;

static void shared_capture_drop(void *payload) {
    SharedCapture *cap = (SharedCapture *)payload;
    faro_str_drop(cap->label);
}

static void coop_task(void *raw) {
    SharedCapture *cap = (SharedCapture *)raw;
    assert(faro_str_eq(cap->label, faro_str_static("shared-msg", 10u)));
    atomic_fetch_add_explicit(cap->counter, cap->weight, memory_order_relaxed);
}

static void parallel_task(void *raw) {
    SharedCapture *cap = (SharedCapture *)raw;
    assert(faro_str_eq(cap->label, faro_str_static("shared-msg", 10u)));
    atomic_fetch_add_explicit(cap->counter, cap->weight, memory_order_relaxed);
}

static void skipped_task(void *raw) {
    SharedCapture *cap = (SharedCapture *)raw;
    atomic_fetch_add_explicit(cap->counter, cap->weight, memory_order_relaxed);
}

static SharedCapture *make_capture(_Atomic uint64_t *counter, FaroStr shared_label, uint64_t weight) {
    SharedCapture *cap = (SharedCapture *)faro_rc_alloc(
        sizeof(SharedCapture), FARO_TAG_CLOSURE, shared_capture_drop);
    cap->counter = counter;
    cap->label = faro_str_dup(shared_label);
    cap->weight = weight;
    return cap;
}

int main(void) {
    faro_rt_reset_stats();
    assert(faro_rt_live_allocs() == 0);

    _Atomic uint64_t counter = 0u;
    FaroStr shared_label = faro_str_from_bytes("shared-msg", 10u);
    assert(shared_label.is_heap);
    /* Mark heap FaroStr multi-threaded BEFORE sharing across spawn_parallel pthreads. */
    faro_rc_mark_mt((void *)shared_label.data);

    FaroTaskScope *scope = faro_task_scope_begin();
    assert(scope != NULL);
    assert(!faro_task_scope_is_cancelled(scope));

    /* 2 cooperative tasks: weight 10 each -> +20 */
    faro_task_scope_spawn(scope, coop_task, make_capture(&counter, shared_label, 10u));
    faro_task_scope_spawn(scope, coop_task, make_capture(&counter, shared_label, 10u));

    /* 4 parallel pthread tasks: weight 100 each -> +400 */
    for (int i = 0; i < 4; i += 1) {
        faro_task_scope_spawn_parallel(
            scope, parallel_task, make_capture(&counter, shared_label, 100u));
    }

    faro_task_scope_end(scope);
    assert(atomic_load_explicit(&counter, memory_order_seq_cst) == 420u);

    /* Now test cancellation: queued cooperative tasks must be skipped, yet their RC envs dropped. */
    _Atomic uint64_t cancel_counter = 0u;
    FaroTaskScope *cancelled_scope = faro_task_scope_begin();
    assert(!faro_task_scope_is_cancelled(cancelled_scope));

    faro_task_scope_spawn(
        cancelled_scope, skipped_task, make_capture(&cancel_counter, shared_label, 999u));
    faro_task_scope_spawn(
        cancelled_scope, skipped_task, make_capture(&cancel_counter, shared_label, 999u));
    faro_task_scope_spawn_parallel(
        cancelled_scope, parallel_task, make_capture(&cancel_counter, shared_label, 7u));

    faro_task_scope_cancel(cancelled_scope);
    assert(faro_task_scope_is_cancelled(cancelled_scope));

    faro_task_scope_end(cancelled_scope);
    /* Only the parallel task ran (+7); both cooperative tasks were skipped. */
    assert(atomic_load_explicit(&cancel_counter, memory_order_seq_cst) == 7u);

    faro_str_drop(shared_label);
    assert(faro_rt_live_allocs() == 0);
    return 0;
}
"#;

    let out = compile_and_run("task_scope_coop_parallel", c_code);
    assert!(
        out.status.success(),
        "task_scope_cooperative_and_parallel_pthreads_with_mt_rc_zero_leaks failed (status {:?}):\nstdout: {}\nstderr: {}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn diff_faro_task_scope_spawn_and_spawn_parallel_zero_leaks() {
    let src = r#"
static TICKS: Atomic<u64> = Atomic.new(0)

pub fn async_bump(x: u64) -> u64 uses [Async] {
    return x + 1
}

pub fn run_tasks(seed: u64, prefix: str) -> u64 uses [Async, Global, Alloc] {
    let label: String = String.concat([prefix, "-work"])
    let weight: i64 = 10
    let done: u64 = task.scope(|s| {
        s.spawn(|| {
            let bump: u64 = async_bump(seed).await
            let _ = TICKS.fetch_add(bump, Ordering.Relaxed)
        })
        s.spawn_parallel(|| {
            if label.len() == 9 && weight == 10 {
                let _ = TICKS.fetch_add(10, Ordering.Relaxed)
            }
        })
        s.spawn_parallel(|| {
            if label.as_str() == "faro-work" {
                let _ = TICKS.fetch_add(10, Ordering.Relaxed)
            }
        })
        return 1
    }).await
    return TICKS.load(Ordering.SeqCst) + done
}

@test
fn test_task_scope_coop_and_parallel() {
    TICKS.store(0, Ordering.SeqCst)
    let total: u64 = run_tasks(4, "faro").await
    // async_bump(4) = 5; two spawn_parallel tasks add 10 each -> 25; done = 1 -> 26.
    assert(total == 26)
    assert(TICKS.load(Ordering.SeqCst) == 25)
}
"#;

    let checked = check_workspace_detailed(&[SourceFile {
        name: "task_scope_diff.faro".to_string(),
        content: src.to_string(),
    }]);
    assert!(
        checked.diagnostics.is_empty(),
        "faro_check diagnostics: {:?}",
        checked.diagnostics
    );
    let mir = lower_workspace(&checked).expect("lower_workspace");

    // 1. Interpreter parity check
    let mut interp = Interpreter::new(mir.clone(), RuntimeConfig::default());
    let report = interp.run_tests(None);
    assert!(
        report.passed == 1 && report.failed == 0 && report.ok,
        "faro-mir @test suite failed: {report:#?}"
    );

    // 2. Freestanding mode cleanly rejects task.scope / TaskScope
    let fs_err = emit_c11(
        &mir,
        &CodegenOptions {
            emit_main: false,
            emit_tests: false,
            check_leaks: false,
            contract_mode: ContractMode::All,
            test_filter: None,
            freestanding: true,
            ..Default::default()
        },
    )
    .expect_err("freestanding mode must reject task.scope/TaskScope");
    assert!(
        fs_err.contains("freestanding"),
        "expected freestanding rejection, got: {fs_err}"
    );

    // 3. Hosted C11 codegen + -Wpedantic compilation + leak check (faro_rt_live_allocs() == 0)
    let emitted = emit_c11(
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
    )
    .expect("emit_c11");
    assert!(
        emitted.c_source.contains("faro_task_scope_begin"),
        "expected faro_task_scope_begin in generated C:\n{}",
        emitted.c_source
    );
    assert!(
        emitted.c_source.contains("faro_task_scope_spawn_parallel"),
        "expected faro_task_scope_spawn_parallel in generated C:\n{}",
        emitted.c_source
    );
    assert!(
        emitted.c_source.contains("faro_env_mark_mt_"),
        "expected faro_env_mark_mt_ for heap String capture in spawn_parallel:\n{}",
        emitted.c_source
    );

    let out = compile_and_run("faro_task_scope_diff", &emitted.c_source);
    assert_eq!(
        out.status.code(),
        Some(0),
        "native C11 binary failed (status {:?}):\nstdout: {}\nstderr: {}\n\nGenerated C:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
        emitted.c_source
    );
}

#[test]
fn mir_task_scope_fallible_body_cancels_queued_tasks_zero_leaks() {
    use faro_diag::Span;
    use faro_mir::{
        MirArg, MirCallee, MirConst, MirFn, MirParam, MirStmt, Operand, Place, Rvalue, Terminator,
    };
    use faro_syntax::ast::ParamMode;
    use faro_types::ty::{PrimTy, RetTy, Ty};
    use std::collections::BTreeSet;

    let base_src = r#"
pub enum ScopeErr { Aborted }

static TICKS: Atomic<u64> = Atomic.new(0)

pub fn read_ticks() -> u64 uses [Global] {
    return TICKS.load(Ordering.SeqCst)
}

pub fn make_heap_msg() -> String uses [Alloc] {
    return String.concat(["heap-", "cancel"])
}
"#;
    let checked = check_workspace_detailed(&[SourceFile {
        name: "task_scope_cancel.faro".to_string(),
        content: base_src.to_string(),
    }]);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let mut prog = lower_workspace(&checked).expect("lower_workspace");
    let sp = Span::new("task_scope_cancel.faro", 0, 0);

    // Queued cooperative task capturing a heap String and incrementing TICKS if run.
    let mut task_fn = MirFn::new(
        "queued_coop_task",
        "task_scope_cancel.faro",
        Ty::Prim(PrimTy::Unit),
        sp.clone(),
    );
    task_fn.is_closure = true;
    let cap_str = task_fn.alloc_local(Some("msg".into()), Ty::Prim(PrimTy::String), false, false);
    task_fn.params.push(MirParam {
        local: cap_str,
        name: "msg".into(),
        mode: ParamMode::Borrow,
        ty: Ty::Prim(PrimTy::String),
    });
    let ticks_ref = task_fn.alloc_local(
        None,
        Ty::Named {
            name: "Atomic".into(),
            args: vec![Ty::Prim(PrimTy::U64)],
        },
        false,
        false,
    );
    let old_val = task_fn.alloc_local(None, Ty::Prim(PrimTy::U64), false, false);
    let bb_ret = task_fn.alloc_block();
    task_fn.push_stmt(
        task_fn.entry_block(),
        MirStmt::Assign(Place::local(ticks_ref), Rvalue::ReadStatic("TICKS".into())),
    );
    task_fn.set_terminator(
        task_fn.entry_block(),
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "Atomic".into(),
                method: "fetch_add".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Copy(Place::local(ticks_ref)),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Const(MirConst::Int(100u64.into(), Ty::Prim(PrimTy::U64))),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Const(MirConst::Int(0u64.into(), Ty::Prim(PrimTy::U64))),
                    inout_place: None,
                },
            ],
            dst: Place::local(old_val),
            next_bb: bb_ret,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    task_fn.set_terminator(bb_ret, Terminator::Return(Operand::Const(MirConst::Unit)));
    let task_fn_id = prog.alloc_fn(task_fn);

    // Fallible scope body: queues `queued_coop_task` and then fails with `ScopeErr.Aborted`.
    let mut body_fn = MirFn::new(
        "failing_scope_body",
        "task_scope_cancel.faro",
        Ty::Prim(PrimTy::U64),
        sp.clone(),
    );
    body_fn.is_closure = true;
    body_fn.is_fallible = true;
    let b_cap = body_fn.alloc_local(Some("msg".into()), Ty::Prim(PrimTy::String), false, false);
    let b_scope = body_fn.alloc_local(
        Some("s".into()),
        Ty::Named {
            name: "TaskScope".into(),
            args: vec![],
        },
        false,
        false,
    );
    body_fn.params.push(MirParam {
        local: b_cap,
        name: "msg".into(),
        mode: ParamMode::Borrow,
        ty: Ty::Prim(PrimTy::String),
    });
    body_fn.params.push(MirParam {
        local: b_scope,
        name: "s".into(),
        mode: ParamMode::Borrow,
        ty: Ty::Named {
            name: "TaskScope".into(),
            args: vec![],
        },
    });
    let cl_local = body_fn.alloc_local(
        None,
        Ty::Fn {
            params: vec![],
            ret: Box::new(RetTy::pure(Ty::Prim(PrimTy::Unit))),
            uses: vec![],
        },
        false,
        false,
    );
    let spawn_dst = body_fn.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
    let err_local = body_fn.alloc_local(
        None,
        Ty::Named {
            name: "ScopeErr".into(),
            args: vec![],
        },
        false,
        false,
    );
    body_fn.push_stmt(
        body_fn.entry_block(),
        MirStmt::Assign(
            Place::local(cl_local),
            Rvalue::Closure {
                fn_id: task_fn_id,
                captures: vec![("msg".into(), Operand::Copy(Place::local(b_cap)))],
            },
        ),
    );
    let bb_fail = body_fn.alloc_block();
    body_fn.set_terminator(
        body_fn.entry_block(),
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "TaskScope".into(),
                method: "spawn".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Copy(Place::local(b_scope)),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Move(Place::local(cl_local)),
                    inout_place: None,
                },
            ],
            dst: Place::local(spawn_dst),
            next_bb: bb_fail,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    body_fn.push_stmt(
        bb_fail,
        MirStmt::Assign(
            Place::local(err_local),
            Rvalue::Enum {
                enum_name: "ScopeErr".into(),
                variant: "Aborted".into(),
                fields: vec![],
            },
        ),
    );
    body_fn.set_terminator(
        bb_fail,
        Terminator::Fail(Operand::Move(Place::local(err_local))),
    );
    let body_fn_id = prog.alloc_fn(body_fn);

    let mut errs = BTreeSet::new();
    errs.insert("ScopeErr".to_string());
    let body_fn_ty = Ty::Fn {
        params: vec![(
            ParamMode::Borrow,
            Ty::Named {
                name: "TaskScope".into(),
                args: vec![],
            },
        )],
        ret: Box::new(RetTy {
            ty: Ty::Prim(PrimTy::U64),
            errors: errs,
        }),
        uses: vec![],
    };

    // Driver @test fn: constructs heap String, runs fallible task.scope, asserts Err & 0 ticks.
    let mut test_fn = MirFn::new(
        "test_fallible_scope_cancel",
        "task_scope_cancel.faro",
        Ty::Prim(PrimTy::Unit),
        sp.clone(),
    );
    let heap_msg = test_fn.alloc_local(None, Ty::Prim(PrimTy::String), false, false);
    let scope_cl = test_fn.alloc_local(None, body_fn_ty, false, false);
    let scope_dst = test_fn.alloc_local(None, Ty::Prim(PrimTy::U64), false, false);
    let ticks_after = test_fn.alloc_local(None, Ty::Prim(PrimTy::U64), false, false);
    let eq_zero = test_fn.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let assert_ok = test_fn.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
    let assert_fail = test_fn.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);

    let bb_scope_ok = test_fn.alloc_block();
    let bb_scope_err = test_fn.alloc_block();
    let bb_assert = test_fn.alloc_block();
    let bb_done = test_fn.alloc_block();
    let bb_after_concat = test_fn.alloc_block();

    let make_heap_msg_id = prog.pub_fn_by_name["make_heap_msg"];
    test_fn.set_terminator(
        test_fn.entry_block(),
        Terminator::Call {
            callee: MirCallee::Fn(make_heap_msg_id),
            args: vec![],
            dst: Place::local(heap_msg),
            next_bb: bb_after_concat,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    test_fn.push_stmt(
        bb_after_concat,
        MirStmt::Assign(
            Place::local(scope_cl),
            Rvalue::Closure {
                fn_id: body_fn_id,
                captures: vec![("msg".into(), Operand::Move(Place::local(heap_msg)))],
            },
        ),
    );
    test_fn.set_terminator(
        bb_after_concat,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "task".into(),
                method: "scope".into(),
            },
            args: vec![MirArg {
                operand: Operand::Copy(Place::local(scope_cl)),
                inout_place: None,
            }],
            dst: Place::local(scope_dst),
            next_bb: bb_scope_ok,
            unwind_fail_bb: Some(bb_scope_err),
            span: sp.clone(),
        },
    );
    // Unexpected Ok branch: fail test
    test_fn.set_terminator(
        bb_scope_ok,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "".into(),
                method: "assert".into(),
            },
            args: vec![MirArg {
                operand: Operand::Const(MirConst::Bool(false)),
                inout_place: None,
            }],
            dst: Place::local(assert_fail),
            next_bb: bb_done,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    // Expected Err branch: verify TICKS == 0 (queued task was cancelled!)
    let read_ticks_id = prog.pub_fn_by_name["read_ticks"];
    test_fn.set_terminator(
        bb_scope_err,
        Terminator::Call {
            callee: MirCallee::Fn(read_ticks_id),
            args: vec![],
            dst: Place::local(ticks_after),
            next_bb: bb_assert,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    test_fn.push_stmt(
        bb_assert,
        MirStmt::Assign(
            Place::local(eq_zero),
            Rvalue::Binary(
                faro_syntax::ast::BinaryOp::Eq,
                Operand::Move(Place::local(ticks_after)),
                Operand::Const(MirConst::Int(0u64.into(), Ty::Prim(PrimTy::U64))),
            ),
        ),
    );
    test_fn.set_terminator(
        bb_assert,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "".into(),
                method: "assert".into(),
            },
            args: vec![MirArg {
                operand: Operand::Move(Place::local(eq_zero)),
                inout_place: None,
            }],
            dst: Place::local(assert_ok),
            next_bb: bb_done,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    test_fn.set_terminator(bb_done, Terminator::Return(Operand::Const(MirConst::Unit)));
    let test_fn_id = prog.alloc_fn(test_fn);
    prog.tests.push(test_fn_id);

    let mut interp = Interpreter::new(prog.clone(), RuntimeConfig::default());
    let report = interp.run_tests(None);
    assert!(
        report.passed == 1 && report.failed == 0 && report.ok,
        "faro-mir fallible cancel test failed: {report:#?}"
    );

    let emitted = emit_c11(
        &prog,
        &CodegenOptions {
            emit_main: false,
            emit_tests: true,
            check_leaks: true,
            contract_mode: ContractMode::All,
            test_filter: None,
            freestanding: false,
            ..Default::default()
        },
    )
    .expect("emit_c11");
    assert!(
        emitted.c_source.contains("faro_task_scope_cancel"),
        "expected faro_task_scope_cancel in generated C:\n{}",
        emitted.c_source
    );

    let out = compile_and_run("mir_task_scope_cancel", &emitted.c_source);
    assert_eq!(
        out.status.code(),
        Some(0),
        "native C11 binary failed (status {:?}):\nstdout: {}\nstderr: {}\n\nGenerated C:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
        emitted.c_source
    );
}

#[test]
fn task_scope_spawn_parallel_nested_vec_string_and_indirect_closure() {
    let src = r#"
static SCORE: Atomic<u64> = Atomic.new(0)

pub fn make_words(prefix: str) -> Vec<String> uses [Alloc] {
    let mut words: Vec<String> = Vec.new()
    words.push(String.concat([prefix, "-alpha"]))
    words.push(String.concat([prefix, "-beta"]))
    return words
}

pub fn run_parallel_indirect(flag: bool) -> u64 uses [Alloc, Async, Global] {
    let words: Vec<String> = make_words("faro")
    let bonus: String = String.concat(["indirect", "-ok"])
    let done: u64 = task.scope(|s| {
        // Direct parallel task capturing Vec<String> (inner FaroStrs must be marked MT)
        s.spawn_parallel(|| {
            if words.len() == 2 && words[0].as_str() == "faro-alpha" && words[1].as_str() == "faro-beta" {
                let mut copied: Vec<String> = words.copy()
                copied.push(String.concat(["local", "-item"]))
                if copied.len() == 3 {
                    let _ = SCORE.fetch_add(10, Ordering.Relaxed)
                }
            }
        })

        // Indirect closure routed through a conditional local binding before spawn_parallel
        let task: fn() = if flag {
            || {
                if words.len() == 2 && bonus.as_str() == "indirect-ok" {
                    let _ = SCORE.fetch_add(20, Ordering.Relaxed)
                }
            }
        } else {
            || {
                let _ = SCORE.fetch_add(1, Ordering.Relaxed)
            }
        }
        s.spawn_parallel(task)
        return 1
    }).await
    return SCORE.load(Ordering.SeqCst) + done
}

@test
fn test_spawn_parallel_nested_vec_string_and_indirect_closure() {
    SCORE.store(0, Ordering.SeqCst)
    let total: u64 = run_parallel_indirect(true).await
    assert(total == 31)
    assert(SCORE.load(Ordering.SeqCst) == 30)
}
"#;

    let checked = check_workspace_detailed(&[SourceFile {
        name: "task_scope_nested_indirect.faro".to_string(),
        content: src.to_string(),
    }]);
    assert!(
        checked.diagnostics.is_empty(),
        "faro_check diagnostics: {:?}",
        checked.diagnostics
    );
    let mir = lower_workspace(&checked).expect("lower_workspace");

    let mut interp = Interpreter::new(mir.clone(), RuntimeConfig::default());
    let report = interp.run_tests(None);
    assert!(
        report.passed == 1 && report.failed == 0 && report.ok,
        "faro-mir @test suite failed: {report:#?}"
    );

    let emitted = emit_c11(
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
    )
    .expect("emit_c11");
    assert!(
        emitted.c_source.contains("faro_vec_mark_mt"),
        "expected faro_vec_mark_mt in generated C:\n{}",
        emitted.c_source
    );
    assert!(
        emitted.c_source.contains(".mark_mt = faro_env_mark_mt_"),
        "expected .mark_mt field populated on capturing FaroClosure:\n{}",
        emitted.c_source
    );

    let out = compile_and_run("faro_task_scope_nested_indirect", &emitted.c_source);
    assert_eq!(
        out.status.code(),
        Some(0),
        "native C11 binary failed (status {:?}):\nstdout: {}\nstderr: {}\n\nGenerated C:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
        emitted.c_source
    );
}

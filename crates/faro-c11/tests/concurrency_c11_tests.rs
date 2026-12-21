use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use faro_c11::{compile_c11_exe, write_runtime_files, CcConfig};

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
    FaroElemOps u8_ops = { sizeof(uint8_t), NULL, NULL, NULL, NULL };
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

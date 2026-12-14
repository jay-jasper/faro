use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use faro_c11::{compile_c11_exe, write_runtime_files, CcConfig, FARO_RT_C, FARO_RT_H};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempTestDir {
    path: PathBuf,
}

impl TempTestDir {
    fn new(label: &str) -> Self {
        let pid = std::process::id();
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("faro_c11_test_{label}_{pid}_{seq}"));
        fs::create_dir_all(&path).expect("create unique temp test dir");
        Self { path }
    }
}

impl Drop for TempTestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn compile_and_run(label: &str, c_code: &str, args: &[&str]) -> Output {
    let dir = TempTestDir::new(label);
    write_runtime_files(&dir.path).expect("write runtime files");
    let c_path = dir.path.join("driver.c");
    let exe_path = dir.path.join("driver_exe");
    fs::write(&c_path, c_code).expect("write C test driver");

    compile_c11_exe(&c_path, &exe_path, &CcConfig::default())
        .unwrap_or_else(|err| panic!("compile_c11_exe failed for {label}: {err}"));

    Command::new(&exe_path)
        .args(args)
        .output()
        .unwrap_or_else(|err| panic!("failed to run {label}: {err}"))
}

#[test]
fn embedded_runtime_constants_are_non_empty() {
    assert!(FARO_RT_H.contains("FaroRcHeader"));
    assert!(FARO_RT_H.contains("FaroUnit"));
    assert!(FARO_RT_C.contains("faro_rc_alloc"));
}

#[test]
fn rc_lifecycle_reuse_and_mt_behavior() {
    let c_code = r#"
#include "faro_rt.h"
#include <assert.h>
#include <stdint.h>
#include <string.h>

static int g_drop_count = 0;
static int g_drop2_count = 0;

static void test_drop(void *payload) {
    (void)payload;
    g_drop_count += 1;
}

static void test_drop2(void *payload) {
    (void)payload;
    g_drop2_count += 1;
}

int main(void) {
    faro_rt_reset_stats();
    assert(faro_rt_live_allocs() == 0);

    FaroUnit unit = {0};
    (void)unit;
    assert(sizeof(FaroUnit) >= 1);

    /* Alloc, alignment, uniqueness, inc/dec, drop callback */
    void *p = faro_rc_alloc(64, 7, test_drop);
    assert(p != NULL);
    assert(((uintptr_t)p % 16u) == 0u);
    assert(faro_rt_live_allocs() == 1);
    assert(faro_rc_is_unique(p));

    faro_rc_inc(p);
    assert(!faro_rc_is_unique(p));
    assert(g_drop_count == 0);

    /* Reset/reuse on shared object must dec old and allocate new pointer */
    void *p_shared_reuse = faro_rc_reset_reuse(p, 32, 9, test_drop2);
    assert(p_shared_reuse != p);
    assert(faro_rt_live_allocs() == 2);
    assert(g_drop_count == 0);
    assert(faro_rc_is_unique(p));
    assert(faro_rc_is_unique(p_shared_reuse));

    /* Drop original */
    faro_rc_dec(p);
    assert(g_drop_count == 1);
    assert(faro_rt_live_allocs() == 1);

    /* Reset/reuse on unique object with sufficient capacity must reuse in-place */
    void *p_reused = faro_rc_reset_reuse(p_shared_reuse, 16, 11, test_drop);
    assert(p_reused == p_shared_reuse);
    assert(g_drop2_count == 0);
    assert(faro_rt_live_allocs() == 1);
    assert(faro_rc_is_unique(p_reused));

    /* Reset/reuse when new_size exceeds alloc_size must dec & alloc fresh */
    void *p_grown = faro_rc_reset_reuse(p_reused, 128, 12, test_drop2);
    assert(p_grown != p_reused);
    assert(g_drop_count == 2);
    assert(faro_rt_live_allocs() == 1);

    /* Mark MT and verify atomic RC inc/dec/uniqueness */
    faro_rc_mark_mt(p_grown);
    assert(faro_rc_is_unique(p_grown));
    faro_rc_inc(p_grown);
    assert(!faro_rc_is_unique(p_grown));
    faro_rc_dec(p_grown);
    assert(faro_rc_is_unique(p_grown));

    /* Reuse on unique MT object stays valid and drops cleanly */
    void *p_mt_reused = faro_rc_reset_reuse(p_grown, 64, 13, test_drop2);
    assert(p_mt_reused == p_grown);
    assert(g_drop2_count == 0);
    faro_rc_dec(p_mt_reused);
    assert(g_drop2_count == 1);
    assert(faro_rt_live_allocs() == 0);

    /* NULL safety & reset_reuse(NULL, 0, ...) */
    faro_rc_inc(NULL);
    faro_rc_dec(NULL);
    assert(!faro_rc_is_unique(NULL));
    faro_rc_mark_mt(NULL);

    void *p_from_null = faro_rc_reset_reuse(NULL, 0, 99, test_drop);
    assert(p_from_null != NULL);
    assert(((uintptr_t)p_from_null % 16u) == 0u);
    assert(faro_rt_live_allocs() == 1);
    assert(faro_rc_is_unique(p_from_null));
    faro_rc_dec(p_from_null);
    assert(g_drop_count == 3);
    assert(faro_rt_live_allocs() == 0);

    return 0;
}
"#;

    let out = compile_and_run("rc_lifecycle", c_code, &[]);
    assert!(
        out.status.success(),
        "rc_lifecycle failed (status={}): stderr={}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn faro_str_operations_and_zero_leak() {
    let c_code = r#"
#include "faro_rt.h"
#include <assert.h>
#include <limits.h>
#include <string.h>

int main(void) {
    faro_rt_reset_stats();

    /* Static string does zero heap allocations */
    FaroStr s_lit = faro_str_static("hello", 5);
    FaroStr s_empty = faro_str_static("", 0);
    assert(!s_lit.is_heap);
    assert(faro_str_len(s_lit) == 5);
    assert(!faro_str_is_empty(s_lit));
    assert(faro_str_is_empty(s_empty));
    assert(faro_rt_live_allocs() == 0);

    /* Dup/drop on static string is a no-op */
    FaroStr s_lit_dup = faro_str_dup(s_lit);
    faro_str_drop(s_lit_dup);
    assert(faro_rt_live_allocs() == 0);

    /* Heap string from bytes, NUL-terminated */
    FaroStr s_world = faro_str_from_bytes(" world", 6);
    assert(s_world.is_heap);
    assert(strcmp(s_world.data, " world") == 0);
    assert(faro_rt_live_allocs() == 1);

    /* Concat */
    FaroStr joined = faro_str_concat(s_lit, s_world);
    assert(joined.is_heap);
    assert(faro_str_len(joined) == 11);
    assert(strcmp(joined.data, "hello world") == 0);
    assert(faro_str_eq(joined, faro_str_static("hello world", 11)));
    assert(!faro_str_eq(joined, faro_str_static("hello", 5)));
    assert(faro_rt_live_allocs() == 2);

    /* Slice */
    FaroStr sub = faro_str_slice(joined, 6, 11, __FILE__, (uint32_t)__LINE__);
    assert(faro_str_eq(sub, faro_str_static("world", 5)));
    assert(strcmp(sub.data, "world") == 0);
    assert(faro_rt_live_allocs() == 3);

    /* Empty slice */
    FaroStr sub_empty = faro_str_slice(joined, 3, 3, __FILE__, (uint32_t)__LINE__);
    assert(faro_str_is_empty(sub_empty));
    assert(faro_rt_live_allocs() == 4);

    /* Dup & drop */
    FaroStr joined_dup = faro_str_dup(joined);
    assert(faro_rt_live_allocs() == 4);
    faro_str_drop(joined);
    assert(faro_rt_live_allocs() == 4);
    faro_str_drop(joined_dup);
    assert(faro_rt_live_allocs() == 3);

    /* Zero-initialized {NULL, 0, false} & faro_str_static(NULL, 0) */
    FaroStr zero_init = { NULL, 0, false };
    FaroStr null_empty = faro_str_static(NULL, 0);
    assert(faro_str_eq(zero_init, s_empty));
    assert(faro_str_eq(null_empty, s_empty));
    FaroStr zero_slice = faro_str_slice(zero_init, 0, 0, __FILE__, (uint32_t)__LINE__);
    assert(faro_str_is_empty(zero_slice));
    faro_str_drop(zero_slice);

    /* from_i64 */
    FaroStr num0 = faro_str_from_i64(0);
    FaroStr num_neg = faro_str_from_i64(-42);
    FaroStr num_min = faro_str_from_i64(INT64_MIN);
    FaroStr num_max = faro_str_from_i64(INT64_MAX);
    assert(faro_str_eq(num0, faro_str_static("0", 1)));
    assert(faro_str_eq(num_neg, faro_str_static("-42", 3)));
    assert(faro_str_eq(num_min, faro_str_static("-9223372036854775808", 20)));
    assert(faro_str_eq(num_max, faro_str_static("9223372036854775807", 19)));

    faro_str_drop(s_world);
    faro_str_drop(sub);
    faro_str_drop(sub_empty);
    faro_str_drop(num0);
    faro_str_drop(num_neg);
    faro_str_drop(num_min);
    faro_str_drop(num_max);
    faro_str_drop(s_lit);

    assert(faro_rt_live_allocs() == 0);
    return 0;
}
"#;

    let out = compile_and_run("faro_str", c_code, &[]);
    assert!(
        out.status.success(),
        "faro_str failed (status={}): stderr={}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn checked_arithmetic_and_traps() {
    let c_code = r#"
#include "faro_rt.h"
#include <assert.h>
#include <limits.h>
#include <string.h>

int main(int argc, char **argv) {
    if (argc == 1) {
        /* Normal arithmetic cases across all integer widths */
        assert(faro_add_i8(100, 27, "t.faro", 1) == 127);
        assert(faro_sub_i8(-100, 28, "t.faro", 2) == -128);
        assert(faro_mul_i8(-16, 8, "t.faro", 3) == -128);
        assert(faro_div_i8(-128, 2, "t.faro", 4) == -64);
        assert(faro_rem_i8(-17, 5, "t.faro", 5) == -2);
        assert(faro_neg_i8(-127, "t.faro", 6) == 127);

        assert(faro_add_i16(30000, 2767, "t.faro", 7) == 32767);
        assert(faro_sub_i16(-30000, 2768, "t.faro", 8) == -32768);
        assert(faro_mul_i16(-100, -300, "t.faro", 9) == 30000);
        assert(faro_div_i16(-32768, 2, "t.faro", 10) == -16384);
        assert(faro_rem_i16(32767, 100, "t.faro", 11) == 67);
        assert(faro_neg_i16(1234, "t.faro", 12) == -1234);

        assert(faro_add_i32(2000000000, 147483647, "t.faro", 13) == INT32_MAX);
        assert(faro_sub_i32(0, 10, "t.faro", 14) == -10);
        assert(faro_mul_i32(-50000, 40000, "t.faro", 15) == -2000000000);
        assert(faro_div_i32(-100, -5, "t.faro", 16) == 20);
        assert(faro_rem_i32(100, 7, "t.faro", 17) == 2);
        assert(faro_neg_i32(-42, "t.faro", 18) == 42);

        assert(faro_add_i64(INT64_MAX - 5, 5, "t.faro", 19) == INT64_MAX);
        assert(faro_sub_i64(INT64_MIN + 5, 5, "t.faro", 20) == INT64_MIN);
        assert(faro_mul_i64(-1, INT64_MAX, "t.faro", 21) == -INT64_MAX);
        assert(faro_div_i64(INT64_MIN, 2, "t.faro", 22) == INT64_MIN / 2);
        assert(faro_rem_i64(-19, 6, "t.faro", 23) == -1);
        assert(faro_neg_i64(INT64_MAX, "t.faro", 24) == -INT64_MAX);

        assert(faro_add_isize(10, -3, "t.faro", 25) == 7);
        assert(faro_sub_isize(10, -3, "t.faro", 26) == 13);
        assert(faro_mul_isize(-3, -4, "t.faro", 27) == 12);
        assert(faro_div_isize(21, -7, "t.faro", 28) == -3);
        assert(faro_rem_isize(21, 6, "t.faro", 29) == 3);
        assert(faro_neg_isize(99, "t.faro", 30) == -99);

        assert(faro_add_u8(200, 55, "t.faro", 31) == 255);
        assert(faro_sub_u8(200, 200, "t.faro", 32) == 0);
        assert(faro_mul_u8(15, 17, "t.faro", 33) == 255);
        assert(faro_div_u8(255, 5, "t.faro", 34) == 51);
        assert(faro_rem_u8(255, 10, "t.faro", 35) == 5);

        assert(faro_add_u16(60000, 5535, "t.faro", 36) == 65535);
        assert(faro_sub_u16(500, 100, "t.faro", 37) == 400);
        assert(faro_mul_u16(255, 257, "t.faro", 38) == 65535);
        assert(faro_div_u16(65535, 3, "t.faro", 39) == 21845);
        assert(faro_rem_u16(65535, 1000, "t.faro", 40) == 535);

        assert(faro_add_u32(UINT32_MAX - 1, 1, "t.faro", 41) == UINT32_MAX);
        assert(faro_sub_u32(10, 10, "t.faro", 42) == 0);
        assert(faro_mul_u32(65535, 65535, "t.faro", 43) == 4294836225u);
        assert(faro_div_u32(100, 4, "t.faro", 44) == 25);
        assert(faro_rem_u32(100, 9, "t.faro", 45) == 1);

        assert(faro_add_u64(UINT64_MAX - 10, 10, "t.faro", 46) == UINT64_MAX);
        assert(faro_sub_u64(42, 42, "t.faro", 47) == 0);
        assert(faro_mul_u64(1000000000ULL, 1000000000ULL, "t.faro", 48) == 1000000000000000000ULL);
        assert(faro_div_u64(UINT64_MAX, 3, "t.faro", 49) == UINT64_MAX / 3);
        assert(faro_rem_u64(100, 7, "t.faro", 50) == 2);

        assert(faro_add_usize(1, 2, "t.faro", 51) == 3);
        assert(faro_sub_usize(5, 2, "t.faro", 52) == 3);
        assert(faro_mul_usize(3, 4, "t.faro", 53) == 12);
        assert(faro_div_usize(12, 3, "t.faro", 54) == 4);
        assert(faro_rem_usize(12, 5, "t.faro", 55) == 2);

        faro_slice_bounds_check(0, 3, "t.faro", 56);
        faro_slice_bounds_check(2, 3, "t.faro", 57);
        return 0;
    }

    const char *mode = argv[1];
    if (strcmp(mode, "i64_add_ovf") == 0) {
        (void)faro_add_i64(INT64_MAX, 1, "trap.faro", 10);
    } else if (strcmp(mode, "i64_div_ovf") == 0) {
        (void)faro_div_i64(INT64_MIN, -1, "trap.faro", 20);
    } else if (strcmp(mode, "i64_neg_ovf") == 0) {
        (void)faro_neg_i64(INT64_MIN, "trap.faro", 25);
    } else if (strcmp(mode, "u64_sub_unf") == 0) {
        (void)faro_sub_u64(0, 1, "trap.faro", 30);
    } else if (strcmp(mode, "u16_mul_ovf") == 0) {
        (void)faro_mul_u16(65535, 65535, "trap.faro", 35);
    } else if (strcmp(mode, "div_zero") == 0) {
        (void)faro_div_i64(10, 0, "trap.faro", 40);
    } else if (strcmp(mode, "slice_oob") == 0) {
        faro_slice_bounds_check(5, 5, "trap.faro", 50);
    } else if (strcmp(mode, "str_slice_oob") == 0) {
        FaroStr s = faro_str_static("abc", 3);
        (void)faro_str_slice(s, 1, 4, "trap.faro", 60);
    } else if (strcmp(mode, "str_concat_ovf_max") == 0) {
        FaroStr a = { "", 0, false };
        FaroStr b = { "", SIZE_MAX, false };
        (void)faro_str_concat(a, b);
    } else if (strcmp(mode, "str_concat_ovf_sum") == 0) {
        FaroStr a = { "a", 1, false };
        FaroStr b = { "", SIZE_MAX - 1u, false };
        (void)faro_str_concat(a, b);
    } else if (strcmp(mode, "str_static_null") == 0) {
        (void)faro_str_static(NULL, 1);
    } else if (strcmp(mode, "i8_rem_ovf") == 0) {
        (void)faro_rem_i8(INT8_MIN, -1, "trap.faro", 70);
    } else if (strcmp(mode, "i8_neg_ovf") == 0) {
        (void)faro_neg_i8(INT8_MIN, "trap.faro", 71);
    } else if (strcmp(mode, "i32_rem_ovf") == 0) {
        (void)faro_rem_i32(INT32_MIN, -1, "trap.faro", 72);
    } else if (strcmp(mode, "i32_neg_ovf") == 0) {
        (void)faro_neg_i32(INT32_MIN, "trap.faro", 73);
    }
    return 1;
}
"#;

    let dir = TempTestDir::new("arith_and_traps");
    write_runtime_files(&dir.path).expect("write runtime files");
    let c_path = dir.path.join("driver.c");
    let exe_path = dir.path.join("driver_exe");
    fs::write(&c_path, c_code).expect("write C driver");
    compile_c11_exe(&c_path, &exe_path, &CcConfig::default()).expect("compile C driver");

    let normal = Command::new(&exe_path).output().expect("run normal cases");
    assert!(
        normal.status.success(),
        "normal arithmetic failed: {}",
        String::from_utf8_lossy(&normal.stderr)
    );

    let trap_cases = [
        ("i64_add_ovf", "faro trap [overflow]:", "at trap.faro:10"),
        ("i64_div_ovf", "faro trap [overflow]:", "at trap.faro:20"),
        ("i64_neg_ovf", "faro trap [overflow]:", "at trap.faro:25"),
        ("u64_sub_unf", "faro trap [overflow]:", "at trap.faro:30"),
        ("u16_mul_ovf", "faro trap [overflow]:", "at trap.faro:35"),
        ("div_zero", "faro trap [div_by_zero]:", "at trap.faro:40"),
        ("slice_oob", "faro trap [bounds]:", "at trap.faro:50"),
        ("str_slice_oob", "faro trap [bounds]:", "at trap.faro:60"),
        ("str_concat_ovf_max", "faro trap [overflow]:", "faro_rt.c:"),
        ("str_concat_ovf_sum", "faro trap [overflow]:", "faro_rt.c:"),
        ("str_static_null", "faro trap [null]:", "faro_rt.c:"),
        ("i8_rem_ovf", "faro trap [overflow]:", "at trap.faro:70"),
        ("i8_neg_ovf", "faro trap [overflow]:", "at trap.faro:71"),
        ("i32_rem_ovf", "faro trap [overflow]:", "at trap.faro:72"),
        ("i32_neg_ovf", "faro trap [overflow]:", "at trap.faro:73"),
    ];

    for (mode, expected_kind, expected_loc) in trap_cases {
        let out = Command::new(&exe_path)
            .arg(mode)
            .output()
            .unwrap_or_else(|err| panic!("failed to run trap case {mode}: {err}"));
        assert_eq!(
            out.status.code(),
            Some(101),
            "expected exit code 101 for {mode}, got {:?}, stderr={}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains(expected_kind) && stderr.contains(expected_loc),
            "unexpected stderr for {mode}: {stderr}"
        );
    }
}

#[test]
fn compile_c11_exe_works_without_prewritten_runtime_files() {
    let dir = TempTestDir::new("auto_rt");
    let c_path = dir.path.join("standalone.c");
    let exe_path = dir.path.join("bin/standalone_exe");
    fs::write(
        &c_path,
        r#"
#include "faro_rt.h"
int main(void) {
    FaroStr s = faro_str_from_i64(123);
    int rc = faro_str_eq(s, faro_str_static("123", 3)) ? 0 : 1;
    faro_str_drop(s);
    return (rc == 0 && faro_rt_live_allocs() == 0) ? 0 : 1;
}
"#,
    )
    .expect("write standalone.c");

    compile_c11_exe(&c_path, &exe_path, &CcConfig::default()).expect("compile standalone.c");
    let out = Command::new(&exe_path)
        .output()
        .expect("run standalone_exe");
    assert!(out.status.success());
}

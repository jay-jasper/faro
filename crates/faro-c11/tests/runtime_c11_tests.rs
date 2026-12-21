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

typedef struct TestBox {
    void *child;
} TestBox;

static void test_box_drop(void *payload) {
    TestBox *b = (TestBox *)payload;
    if (b->child != NULL) {
        faro_rc_dec(b->child);
        b->child = NULL;
    }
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

    /* Reset/reuse on unique object with sufficient capacity must reuse in-place and run old drop_fn */
    void *p_reused = faro_rc_reset_reuse(p_shared_reuse, 16, 11, test_drop);
    assert(p_reused == p_shared_reuse);
    assert(g_drop2_count == 1);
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

    /* Reuse on unique MT object runs old drop_fn once, stays valid, and drops cleanly once */
    void *p_mt_reused = faro_rc_reset_reuse(p_grown, 64, 13, test_drop2);
    assert(p_mt_reused == p_grown);
    assert(g_drop2_count == 2);
    faro_rc_dec(p_mt_reused);
    assert(g_drop2_count == 3);
    assert(faro_rt_live_allocs() == 0);

    /* Child RC field is dropped once on in-place reuse and once on final drop (zero leaks/double-frees) */
    void *child1 = faro_rc_alloc(16, 1, test_drop);
    TestBox *box1 = (TestBox *)faro_rc_alloc(sizeof(TestBox), 2, test_box_drop);
    box1->child = child1;
    assert(faro_rt_live_allocs() == 2);
    TestBox *box2 = (TestBox *)faro_rc_reset_reuse(box1, sizeof(TestBox), 2, test_box_drop);
    assert(box2 == box1);
    assert(g_drop_count == 3);
    assert(faro_rt_live_allocs() == 1);
    box2->child = faro_rc_alloc(16, 1, test_drop);
    assert(faro_rt_live_allocs() == 2);
    faro_rc_dec(box2);
    assert(g_drop_count == 4);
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
    assert(g_drop_count == 5);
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
    } else if (strcmp(mode, "str_from_bytes_null") == 0) {
        (void)faro_str_from_bytes(NULL, 1);
    } else if (strcmp(mode, "str_concat_slice_null_parts") == 0) {
        FaroSlice parts = { NULL, 1 };
        (void)faro_str_concat_slice(parts);
    } else if (strcmp(mode, "str_concat_slice_null_elem") == 0) {
        FaroStr elems[1] = { { NULL, 2, false } };
        FaroSlice parts = { elems, 1 };
        (void)faro_str_concat_slice(parts);
    } else if (strcmp(mode, "str_fmt_null_tmpl") == 0) {
        FaroStr tmpl = { NULL, 2, false };
        FaroSlice args = { NULL, 0 };
        (void)faro_str_fmt(tmpl, args);
    } else if (strcmp(mode, "str_fmt_null_args") == 0) {
        FaroStr tmpl = faro_str_static("{}", 2);
        FaroSlice args = { NULL, 1 };
        (void)faro_str_fmt(tmpl, args);
    } else if (strcmp(mode, "str_fmt_null_arg_elem") == 0) {
        FaroStr tmpl = faro_str_static("{}", 2);
        FaroStr elems[1] = { { NULL, 3, false } };
        FaroSlice args = { elems, 1 };
        (void)faro_str_fmt(tmpl, args);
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
        ("str_from_bytes_null", "faro trap [null]:", "faro_rt.c:"),
        (
            "str_concat_slice_null_parts",
            "faro trap [null]:",
            "faro_rt.c:",
        ),
        (
            "str_concat_slice_null_elem",
            "faro trap [null]:",
            "faro_rt.c:",
        ),
        ("str_fmt_null_tmpl", "faro trap [null]:", "faro_rt.c:"),
        ("str_fmt_null_args", "faro trap [null]:", "faro_rt.c:"),
        ("str_fmt_null_arg_elem", "faro trap [null]:", "faro_rt.c:"),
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

#[test]
fn faro_vec_operations_fbip_cow_and_zero_leak() {
    let c_code = r#"
#include "faro_rt.h"
#include <assert.h>
#include <stdint.h>
#include <string.h>

int main(int argc, char **argv) {
    if (argc > 1) {
        FaroElemOps i64_ops = { sizeof(int64_t), NULL, NULL, NULL, NULL, NULL };
        FaroVec v = faro_vec_new(i64_ops);
        int64_t x = 42;
        faro_vec_push(&v, &x);
        if (strcmp(argv[1], "get_oob") == 0) {
            (void)faro_vec_get(v, 1, "vec_trap.faro", 11);
        } else if (strcmp(argv[1], "set_oob") == 0) {
            faro_vec_set(&v, 1, &x, "vec_trap.faro", 22);
        }
        faro_vec_drop(v);
        return 1;
    }

    faro_rt_reset_stats();
    assert(faro_rt_live_allocs() == 0);

    /* 1. Primitive int64_t vec: push, grow, FBIP pointer stability, get, set, pop, clear */
    FaroElemOps i64_ops = { sizeof(int64_t), NULL, NULL, NULL, NULL, NULL };
    FaroVec v = faro_vec_new(i64_ops);
    assert(faro_vec_is_empty(v));
    assert(faro_vec_len(v) == 0);
    assert(faro_vec_as_slice(v).ptr == NULL);
    assert(faro_vec_as_slice(v).len == 0);

    for (int64_t i = 0; i < 4; i += 1) {
        faro_vec_push(&v, &i);
    }
    assert(faro_vec_len(v) == 4);
    assert(!faro_vec_is_empty(v));

    /* FBIP: when unique and capacity >= len + 1, push/set/pop mutate in-place */
    const void *stable_ptr = faro_vec_as_slice(v).ptr;
    assert(stable_ptr != NULL);
    int64_t val4 = 40;
    faro_vec_push(&v, &val4);
    assert(faro_vec_as_slice(v).ptr == stable_ptr);
    assert(faro_vec_len(v) == 5);

    int64_t replacement = 99;
    faro_vec_set(&v, 2, &replacement, "test.faro", 1);
    assert(faro_vec_as_slice(v).ptr == stable_ptr);
    assert(*(const int64_t *)faro_vec_get(v, 2, "test.faro", 2) == 99);

    int64_t popped = 0;
    assert(faro_vec_pop(&v, &popped));
    assert(popped == 40);
    assert(faro_vec_as_slice(v).ptr == stable_ptr);
    assert(faro_vec_len(v) == 4);

    /* Grow past initial capacity (8 -> 16 -> 32) */
    for (int64_t i = 4; i < 20; i += 1) {
        faro_vec_push(&v, &i);
    }
    assert(faro_vec_len(v) == 20);
    assert(*(const int64_t *)faro_vec_get(v, 0, "test.faro", 3) == 0);
    assert(*(const int64_t *)faro_vec_get(v, 2, "test.faro", 4) == 99);
    assert(*(const int64_t *)faro_vec_get(v, 19, "test.faro", 5) == 19);

    /* 2. CoW isolation when shared */
    FaroVec v_shared = faro_vec_dup(v);
    const void *orig_ptr = faro_vec_as_slice(v).ptr;
    assert(faro_vec_as_slice(v_shared).ptr == orig_ptr);

    int64_t extra = 777;
    faro_vec_push(&v_shared, &extra);
    assert(faro_vec_as_slice(v_shared).ptr != orig_ptr);
    assert(faro_vec_len(v_shared) == 21);
    assert(faro_vec_len(v) == 20);
    assert(*(const int64_t *)faro_vec_get(v_shared, 20, "test.faro", 6) == 777);

    int64_t new_zero = -5;
    faro_vec_set(&v, 0, &new_zero, "test.faro", 7);
    assert(*(const int64_t *)faro_vec_get(v, 0, "test.faro", 8) == -5);
    assert(*(const int64_t *)faro_vec_get(v_shared, 0, "test.faro", 9) == 0);

    /* Clear on shared vs unique */
    FaroVec v_shared2 = faro_vec_dup(v_shared);
    faro_vec_clear(&v_shared2);
    assert(faro_vec_is_empty(v_shared2));
    assert(faro_vec_len(v_shared) == 21);

    faro_vec_clear(&v);
    assert(faro_vec_is_empty(v));
    assert(!faro_vec_pop(&v, &popped));

    faro_vec_drop(v);
    faro_vec_drop(v_shared);
    faro_vec_drop(v_shared2);
    assert(faro_rt_live_allocs() == 0);

    /* 2b. Self-aliasing push across growth boundary and self-aliasing set */
    FaroVec v_alias = faro_vec_new(i64_ops);
    for (int64_t i = 0; i < 8; i += 1) {
        int64_t val = 100 + i;
        faro_vec_push(&v_alias, &val);
    }
    /* len == 8 == cap: pushing element 0 triggers reallocation 8 -> 16 */
    faro_vec_push(&v_alias, faro_vec_get(v_alias, 0, "test.faro", 90));
    assert(faro_vec_len(v_alias) == 9);
    assert(*(const int64_t *)faro_vec_get(v_alias, 8, "test.faro", 91) == 100);

    /* Self-aliasing set on slot 0 must be a safe no-op */
    faro_vec_set(&v_alias, 0, faro_vec_get(v_alias, 0, "test.faro", 92), "test.faro", 93);
    assert(*(const int64_t *)faro_vec_get(v_alias, 0, "test.faro", 94) == 100);
    faro_vec_drop(v_alias);
    assert(faro_rt_live_allocs() == 0);

    /* 3. FaroStr elements (FARO_ELEM_OPS_STR): move, dup on CoW, drop on set/pop/clear/drop */
    FaroVec sv_clear = faro_vec_new(FARO_ELEM_OPS_STR);
    for (int i = 0; i < 3; i += 1) {
        FaroStr s = faro_str_from_i64(1000 + i);
        faro_vec_push(&sv_clear, &s);
    }
    int64_t allocs_before_clear = faro_rt_live_allocs();
    assert(allocs_before_clear == 5); /* FaroVecInner + data buffer + 3 heap strings */
    faro_vec_clear(&sv_clear);
    assert(faro_vec_is_empty(sv_clear));
    assert(faro_rt_live_allocs() == 2); /* FaroVecInner + retained data buffer */
    faro_vec_drop(sv_clear);
    assert(faro_rt_live_allocs() == 0);

    FaroVec sv = faro_vec_new(FARO_ELEM_OPS_STR);
    for (int i = 0; i < 10; i += 1) {
        FaroStr s = faro_str_from_i64(i * 10);
        faro_vec_push(&sv, &s);
    }
    FaroVec sv_cow = faro_vec_dup(sv);
    FaroStr rep = faro_str_from_bytes("replaced", 8);
    faro_vec_set(&sv_cow, 3, &rep, "test.faro", 10);

    const FaroStr *orig3 = (const FaroStr *)faro_vec_get(sv, 3, "test.faro", 11);
    const FaroStr *cow3 = (const FaroStr *)faro_vec_get(sv_cow, 3, "test.faro", 12);
    assert(faro_str_eq(*orig3, faro_str_static("30", 2)));
    assert(faro_str_eq(*cow3, faro_str_static("replaced", 8)));

    /* Pop with NULL out_elem drops popped string, pop with out_elem moves it */
    assert(faro_vec_pop(&sv_cow, NULL));
    FaroStr popped_str;
    assert(faro_vec_pop(&sv_cow, &popped_str));
    assert(faro_str_eq(popped_str, faro_str_static("80", 2)));
    faro_str_drop(popped_str);

    faro_vec_drop(sv);
    faro_vec_drop(sv_cow);
    assert(faro_rt_live_allocs() == 0);

    /* 4. Zero-sized elements & zero-initialized handle safety */
    FaroElemOps z_ops = { 0, NULL, NULL, NULL, NULL, NULL };
    FaroVec zv = faro_vec_new(z_ops);
    faro_vec_push(&zv, NULL);
    faro_vec_push(&zv, NULL);
    assert(faro_vec_len(zv) == 2);
    assert(faro_vec_get(zv, 1, "test.faro", 13) != NULL);
    assert(faro_vec_as_slice(zv).ptr != NULL);
    assert(faro_vec_as_slice(zv).len == 2);
    FaroVec zv2 = faro_vec_copy(zv);
    assert(faro_vec_pop(&zv2, NULL));
    assert(faro_vec_len(zv2) == 1);
    assert(faro_vec_len(zv) == 2);
    faro_vec_drop(zv);
    faro_vec_drop(zv2);

    FaroVec null_vec = { NULL };
    assert(faro_vec_len(null_vec) == 0);
    assert(faro_vec_is_empty(null_vec));
    faro_vec_drop(null_vec);
    assert(faro_rt_live_allocs() == 0);

    return 0;
}
"#;

    let dir = TempTestDir::new("faro_vec");
    write_runtime_files(&dir.path).expect("write runtime files");
    let c_path = dir.path.join("driver.c");
    let exe_path = dir.path.join("driver_exe");
    fs::write(&c_path, c_code).expect("write C driver");
    compile_c11_exe(&c_path, &exe_path, &CcConfig::default()).expect("compile C driver");

    let normal = Command::new(&exe_path).output().expect("run faro_vec");
    assert!(
        normal.status.success(),
        "faro_vec failed: {}",
        String::from_utf8_lossy(&normal.stderr)
    );

    for (mode, expected_loc) in [
        ("get_oob", "at vec_trap.faro:11"),
        ("set_oob", "at vec_trap.faro:22"),
    ] {
        let out = Command::new(&exe_path)
            .arg(mode)
            .output()
            .expect("run faro_vec trap");
        assert_eq!(out.status.code(), Some(101));
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("faro trap [bounds]:") && stderr.contains(expected_loc),
            "unexpected stderr for {mode}: {stderr}"
        );
    }
}

#[test]
fn faro_map_operations_rehash_cow_and_zero_leak() {
    let c_code = r#"
#include "faro_rt.h"
#include <assert.h>
#include <stdint.h>
#include <string.h>

static uint64_t const_hash_i64(const void *elem) {
    (void)elem;
    return UINT64_C(42);
}

int main(void) {
    faro_rt_reset_stats();
    assert(faro_rt_live_allocs() == 0);

    /* 1. Primitive int64_t -> int64_t: insert >80 keys (multiple rehashes), overwrite, remove, tombstones */
    FaroElemOps i64_ops = { sizeof(int64_t), NULL, NULL, NULL, NULL, NULL };
    FaroMap m = faro_map_new(i64_ops, i64_ops);
    assert(faro_map_len(m) == 0);

    for (int64_t i = 0; i < 100; i += 1) {
        int64_t k = i;
        int64_t v = i * 3 + 1;
        assert(faro_map_insert(&m, &k, &v) == true);
    }
    assert(faro_map_len(m) == 100);

    for (int64_t i = 0; i < 100; i += 1) {
        assert(faro_map_contains(m, &i));
        const int64_t *got = (const int64_t *)faro_map_get(m, &i);
        assert(got != NULL && *got == i * 3 + 1);
    }
    int64_t missing = 9999;
    assert(!faro_map_contains(m, &missing));
    assert(faro_map_get(m, &missing) == NULL);

    /* Overwrite existing key returns false */
    int64_t k50 = 50;
    int64_t v50_new = 5050;
    assert(faro_map_insert(&m, &k50, &v50_new) == false);
    assert(faro_map_len(m) == 100);
    assert(*(const int64_t *)faro_map_get(m, &k50) == 5050);

    /* Remove odd keys (creating tombstones) and verify even keys remain reachable */
    for (int64_t i = 1; i < 100; i += 2) {
        int64_t out = 0;
        assert(faro_map_remove(&m, &i, &out) == true);
        assert(out == i * 3 + 1);
        assert(!faro_map_contains(m, &i));
        assert(faro_map_get(m, &i) == NULL);
    }
    assert(faro_map_len(m) == 50);
    for (int64_t i = 0; i < 100; i += 2) {
        const int64_t *got = (const int64_t *)faro_map_get(m, &i);
        int64_t expected = (i == 50) ? 5050 : (i * 3 + 1);
        assert(got != NULL && *got == expected);
    }

    /* Re-insert over tombstones & remove absent key */
    assert(faro_map_remove(&m, &missing, NULL) == false);
    for (int64_t i = 1; i < 100; i += 2) {
        int64_t v = i * 10;
        assert(faro_map_insert(&m, &i, &v) == true);
    }
    assert(faro_map_len(m) == 100);
    for (int64_t i = 1; i < 100; i += 2) {
        const int64_t *got = (const int64_t *)faro_map_get(m, &i);
        assert(got != NULL && *got == i * 10);
    }
    faro_map_drop(m);
    assert(faro_rt_live_allocs() == 0);

    /* 2. FaroStr keys and FaroStr values + shared CoW isolation */
    FaroMap sm = faro_map_new(FARO_ELEM_OPS_STR, FARO_ELEM_OPS_STR);
    for (int64_t i = 0; i < 85; i += 1) {
        FaroStr num = faro_str_from_i64(i);
        FaroStr k = faro_str_concat(faro_str_static("key_", 4), num);
        FaroStr v = faro_str_concat(faro_str_static("val_", 4), num);
        faro_str_drop(num);
        assert(faro_map_insert(&sm, &k, &v) == true);
    }
    assert(faro_map_len(sm) == 85);

    /* Overwrite an existing FaroStr key: old value and duplicate key must be dropped */
    FaroStr dup_k = faro_str_from_bytes("key_42", 6);
    FaroStr new_v = faro_str_from_bytes("updated_42", 10);
    assert(faro_map_insert(&sm, &dup_k, &new_v) == false);
    assert(faro_map_len(sm) == 85);

    /* CoW detach on insert and remove */
    FaroMap sm_cow = faro_map_dup(sm);
    FaroStr extra_k = faro_str_from_bytes("extra", 5);
    FaroStr extra_v = faro_str_from_bytes("hello", 5);
    assert(faro_map_insert(&sm_cow, &extra_k, &extra_v) == true);

    FaroStr rm_key = faro_str_static("key_10", 6);
    assert(faro_map_remove(&sm_cow, &rm_key, NULL) == true);
    /* Removing absent key on shared map does not corrupt original */
    FaroStr absent_k = faro_str_static("nope", 4);
    assert(faro_map_remove(&sm, &absent_k, NULL) == false);

    assert(faro_map_len(sm) == 85);
    assert(faro_map_len(sm_cow) == 85);
    assert(!faro_map_contains(sm, &extra_k));
    assert(faro_map_contains(sm, &rm_key));
    assert(!faro_map_contains(sm_cow, &rm_key));

    FaroStr lookup_42 = faro_str_static("key_42", 6);
    const FaroStr *got_42 = (const FaroStr *)faro_map_get(sm, &lookup_42);
    assert(got_42 != NULL && faro_str_eq(*got_42, faro_str_static("updated_42", 10)));

    /* Direct faro_map_copy produces an independent deep copy */
    FaroMap sm_copied = faro_map_copy(sm);
    assert(faro_map_len(sm_copied) == faro_map_len(sm));
    FaroStr copy_rm = faro_str_static("key_42", 6);
    assert(faro_map_remove(&sm_copied, &copy_rm, NULL) == true);
    assert(faro_map_contains(sm, &lookup_42));
    assert(!faro_map_contains(sm_copied, &copy_rm));

    faro_map_drop(sm);
    faro_map_drop(sm_cow);
    faro_map_drop(sm_copied);
    assert(faro_rt_live_allocs() == 0);

    /* 3. Constant-hash probe chain [K1, TOMBSTONE(K2), K3] & same-capacity tombstone rehash */
    FaroElemOps const_key_ops = { sizeof(int64_t), NULL, NULL, NULL, const_hash_i64, NULL };
    FaroMap cm = faro_map_new(const_key_ops, i64_ops);
    int64_t ck1 = 1, cv1 = 10;
    int64_t ck2 = 2, cv2 = 20;
    int64_t ck3 = 3, cv3 = 30;
    assert(faro_map_insert(&cm, &ck1, &cv1) == true);
    assert(faro_map_insert(&cm, &ck2, &cv2) == true);
    assert(faro_map_insert(&cm, &ck3, &cv3) == true);

    /* Removing K2 leaves [K1, TOMBSTONE(K2), K3]; updating K3 must not insert a duplicate */
    assert(faro_map_remove(&cm, &ck2, NULL) == true);
    int64_t cv3_new = 300;
    assert(faro_map_insert(&cm, &ck3, &cv3_new) == false);
    assert(faro_map_len(cm) == 2);
    assert(*(const int64_t *)faro_map_get(cm, &ck1) == 10);
    assert(*(const int64_t *)faro_map_get(cm, &ck3) == 300);

    /* Fill up to 11 live slots (cap=16), then remove 9 so len=2 and tombstones=9 -> triggers same-cap rehash */
    for (int64_t i = 10; i < 19; i += 1) {
        int64_t v = i * 100;
        assert(faro_map_insert(&cm, &i, &v) == true);
    }
    assert(faro_map_len(cm) == 11);
    for (int64_t i = 10; i < 19; i += 1) {
        assert(faro_map_remove(&cm, &i, NULL) == true);
    }
    assert(faro_map_len(cm) == 2);

    /* Insert K4 when len=2, tombstones=9 (used_next=12 >= 16*0.7, len+1 <= 16/2): purges tombstones */
    int64_t ck4 = 4, cv4 = 40;
    assert(faro_map_insert(&cm, &ck4, &cv4) == true);
    assert(faro_map_len(cm) == 3);
    assert(*(const int64_t *)faro_map_get(cm, &ck1) == 10);
    assert(*(const int64_t *)faro_map_get(cm, &ck3) == 300);
    assert(*(const int64_t *)faro_map_get(cm, &ck4) == 40);
    assert(!faro_map_contains(cm, &ck2));
    faro_map_drop(cm);
    assert(faro_rt_live_allocs() == 0);

    /* 4. Zero-sized key & value */
    FaroElemOps z_ops = { 0, NULL, NULL, NULL, NULL, NULL };
    FaroMap zm = faro_map_new(z_ops, z_ops);
    assert(faro_map_insert(&zm, NULL, NULL) == true);
    assert(faro_map_insert(&zm, NULL, NULL) == false);
    assert(faro_map_contains(zm, NULL));
    assert(faro_map_get(zm, NULL) != NULL);
    assert(faro_map_remove(&zm, NULL, NULL) == true);
    assert(faro_map_get(zm, NULL) == NULL);
    faro_map_drop(zm);
    assert(faro_rt_live_allocs() == 0);

    return 0;
}
"#;

    let out = compile_and_run("faro_map", c_code, &[]);
    assert!(
        out.status.success(),
        "faro_map failed (status={}): stderr={}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn faro_store_generational_handles_and_zero_leak() {
    let c_code = r#"
#include "faro_rt.h"
#include <assert.h>
#include <stdint.h>

int main(void) {
    faro_rt_reset_stats();
    assert(faro_rt_live_allocs() == 0);

    /* 1. Generational handles, get, get_mut, remove, slot reuse, stats */
    FaroElemOps i64_ops = { sizeof(int64_t), NULL, NULL, NULL, NULL, NULL };
    FaroStore store = faro_store_new(i64_ops);
    assert(faro_store_len(store) == 0);

    /* Zero handle is always invalid */
    FaroHandle zero_h = { 0u, 0u };
    assert(faro_store_get(store, zero_h) == NULL);
    assert(faro_store_get_mut(&store, zero_h) == NULL);
    assert(!faro_store_remove(&store, zero_h, NULL));

    int64_t v0 = 100;
    int64_t v1 = 200;
    int64_t v2 = 300;
    FaroHandle h0 = faro_store_insert(&store, &v0);
    FaroHandle h1 = faro_store_insert(&store, &v1);
    FaroHandle h2 = faro_store_insert(&store, &v2);
    assert(h0.index == 0u && h0.gen == 1u);
    assert(h1.index == 1u && h1.gen == 1u);
    assert(h2.index == 2u && h2.gen == 1u);
    assert(faro_store_len(store) == 3);

    int64_t *p1 = (int64_t *)faro_store_get_mut(&store, h1);
    assert(p1 != NULL && *p1 == 200);
    *p1 = 250;
    assert(*(const int64_t *)faro_store_get(store, h1) == 250);

    /* Remove h1 and verify stale handle returns NULL */
    int64_t removed_val = 0;
    assert(faro_store_remove(&store, h1, &removed_val));
    assert(removed_val == 250);
    assert(!faro_store_remove(&store, h1, NULL));
    assert(faro_store_get(store, h1) == NULL);
    assert(faro_store_get_mut(&store, h1) == NULL);
    assert(faro_store_len(store) == 2);

    /* Re-insert reuses slot 1 with incremented generation (2); old h1 stays stale! */
    int64_t v_reused = 999;
    FaroHandle h1_new = faro_store_insert(&store, &v_reused);
    assert(h1_new.index == h1.index);
    assert(h1_new.gen == 2u);
    assert(faro_store_get(store, h1) == NULL);
    assert(*(const int64_t *)faro_store_get(store, h1_new) == 999);

    FaroStoreStats stats = faro_store_stats(store);
    assert(stats.live_len == 3);
    assert(stats.total_slots == 3);
    assert(stats.free_slots == 0);
    assert(stats.total_inserts == 4);
    assert(stats.total_removes == 1);

    /* Grow past initial slot_cap (16) and freelist cap (16) */
    FaroHandle extra[24];
    for (int i = 0; i < 24; i += 1) {
        int64_t val = 1000 + i;
        extra[i] = faro_store_insert(&store, &val);
    }
    for (int i = 0; i < 20; i += 1) {
        assert(faro_store_remove(&store, extra[i], NULL));
        assert(faro_store_get(store, extra[i]) == NULL);
    }
    stats = faro_store_stats(store);
    assert(stats.live_len == 7);
    assert(stats.total_slots == 27);
    assert(stats.free_slots == 20);
    assert(stats.total_inserts == 28);
    assert(stats.total_removes == 21);

    faro_store_drop(store);
    assert(faro_rt_live_allocs() == 0);

    /* 2. FaroStore with FaroStr elements, dup/shared RC, and zero-leak drop */
    FaroStore s_str = faro_store_new(FARO_ELEM_OPS_STR);
    FaroStore s_str_alias = faro_store_dup(s_str);

    FaroStr a = faro_str_from_bytes("alpha", 5);
    FaroStr b = faro_str_from_bytes("beta", 4);
    FaroStr c = faro_str_from_bytes("gamma", 5);
    FaroHandle ha = faro_store_insert(&s_str, &a);
    FaroHandle hb = faro_store_insert(&s_str_alias, &b);
    FaroHandle hc = faro_store_insert(&s_str, &c);

    const FaroStr *got_a = (const FaroStr *)faro_store_get(s_str_alias, ha);
    const FaroStr *got_b = (const FaroStr *)faro_store_get(s_str, hb);
    assert(got_a != NULL && faro_str_eq(*got_a, faro_str_static("alpha", 5)));
    assert(got_b != NULL && faro_str_eq(*got_b, faro_str_static("beta", 4)));

    /* Remove ha with NULL drops "alpha" immediately; remove hc with out_elem moves "gamma" out */
    assert(faro_store_remove(&s_str, ha, NULL));
    assert(faro_store_get(s_str_alias, ha) == NULL);
    FaroStr removed_c;
    assert(faro_store_remove(&s_str, hc, &removed_c));
    assert(faro_str_eq(removed_c, faro_str_static("gamma", 5)));
    faro_str_drop(removed_c);
    assert(faro_store_get(s_str_alias, hc) == NULL);

    /* Drop first alias: "beta" must remain alive in s_str_alias */
    faro_store_drop(s_str);
    got_b = (const FaroStr *)faro_store_get(s_str_alias, hb);
    assert(got_b != NULL && faro_str_eq(*got_b, faro_str_static("beta", 4)));

    /* Drop final alias: "beta" is dropped and all allocs reach 0 */
    faro_store_drop(s_str_alias);
    assert(faro_rt_live_allocs() == 0);

    /* 3. Zero-sized elements in FaroStore */
    FaroElemOps z_ops = { 0, NULL, NULL, NULL, NULL, NULL };
    FaroStore zs = faro_store_new(z_ops);
    FaroHandle zh = faro_store_insert(&zs, NULL);
    assert(faro_store_get(zs, zh) != NULL);
    assert(faro_store_get_mut(&zs, zh) != NULL);
    assert(faro_store_remove(&zs, zh, NULL));
    assert(faro_store_get(zs, zh) == NULL);
    faro_store_drop(zs);
    assert(faro_rt_live_allocs() == 0);

    return 0;
}
"#;

    let out = compile_and_run("faro_store", c_code, &[]);
    assert!(
        out.status.success(),
        "faro_store failed (status={}): stderr={}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
}

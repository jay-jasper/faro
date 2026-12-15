use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use faro_c11::{compile_c11_exe, emit_c11, write_runtime_files, CcConfig, CodegenOptions};
use faro_check::{check_workspace_detailed, SourceFile};
use faro_mir::{lower_workspace, Interpreter, MirProgram, RuntimeConfig};

static DIFF_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDiffDir {
    path: PathBuf,
}

impl TempDiffDir {
    fn new(label: &str) -> Self {
        let pid = std::process::id();
        let seq = DIFF_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("faro_c11_diff_{label}_{pid}_{seq}"));
        fs::create_dir_all(&path).expect("create temp diff test dir");
        Self { path }
    }
}

impl Drop for TempDiffDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn lower_faro_src(label: &str, src: &str) -> MirProgram {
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

fn compile_and_run_c11(label: &str, mir: &MirProgram, opts: &CodegenOptions) -> (String, Output) {
    let emitted =
        emit_c11(mir, opts).unwrap_or_else(|err| panic!("emit_c11 failed for {label}: {err}"));

    let dir = TempDiffDir::new(label);
    write_runtime_files(&dir.path).expect("write runtime files");
    let c_path = dir.path.join("program.c");
    let exe_path = dir.path.join("program_exe");
    fs::write(&c_path, &emitted.c_source).expect("write generated C11 source");

    compile_c11_exe(&c_path, &exe_path, &CcConfig::default()).unwrap_or_else(|err| {
        panic!(
            "compile_c11_exe failed for {label}: {err}\n\nGenerated C:\n{}",
            emitted.c_source
        )
    });

    let out = Command::new(&exe_path)
        .output()
        .unwrap_or_else(|err| panic!("failed to execute {label}: {err}"));
    (emitted.c_source, out)
}

fn assert_differential_tests_pass(label: &str, faro_src: &str) -> String {
    let mir = lower_faro_src(label, faro_src);

    let mut interp = Interpreter::new(mir.clone(), RuntimeConfig::default());
    let report = interp.run_tests(None);
    assert!(
        report.passed > 0 && report.failed == 0 && report.ok,
        "faro-mir @test suite failed for {label}: {report:#?}"
    );

    let (c_src, out) = compile_and_run_c11(
        label,
        &mir,
        &CodegenOptions {
            emit_main: false,
            emit_tests: true,
            check_leaks: true,
        },
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "native C11 binary failed for {label} (status {:?}):\nstdout: {}\nstderr: {}\n\nGenerated C:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
        c_src
    );
    c_src
}

#[test]
fn diff_arithmetic_loops_recursion_const_and_static() {
    let src = r#"
const BASE_OFFSET: i64 = 100
const FLAG_MASK: u32 = 0x0F

static SCALE: i64 = 3

fn fib(n: i64) -> i64 {
    if n <= 1 {
        return n
    }
    return fib(n - 1) + fib(n - 2)
}

fn gcd(a0: i64, b0: i64) -> i64 {
    let mut a: i64 = a0
    let mut b: i64 = b0
    while b != 0 {
        let t: i64 = a % b
        a = b
        b = t
    }
    return a
}

fn sum_with_continue_and_break(limit: i64) -> i64 {
    let mut total: i64 = 0
    for i in 0..limit {
        if i % 2 == 0 {
            continue
        }
        if i >= 9 {
            break
        }
        total = total + i
    }
    return total
}

fn scaled_offset(delta: i64) -> i64 {
    return BASE_OFFSET + delta * SCALE
}

@test
fn test_arithmetic_and_bitwise() {
    let a: i64 = -15
    let b: i64 = 4
    assert(-a == 15)
    assert(a + b == -11)
    assert(a - b == -19)
    assert(a * b == -60)
    assert(a / b == -3)
    assert(a % b == -3)

    let bits: u32 = 0xA5
    let shift4: u32 = 4
    let shift2: u32 = 2
    let one32: u32 = 1
    let thirty_two32: u32 = 32
    assert((bits & FLAG_MASK) == 0x05)
    assert((bits | 0x0A) == 0xAF)
    assert((bits ^ 0xFF) == 0x5A)
    assert((one32 << shift4) == 16)
    assert((thirty_two32 >> shift2) == 8)
    assert(!false)
    assert(!(!true))
}

@test
fn test_loops_and_recursion() {
    assert(fib(0) == 0)
    assert(fib(1) == 1)
    assert(fib(10) == 55)
    assert(gcd(48, 18) == 6)
    assert(gcd(105, 252) == 21)
    assert(sum_with_continue_and_break(20) == 1 + 3 + 5 + 7)
}

@test
fn test_const_and_static() {
    assert(BASE_OFFSET == 100)
    assert(SCALE == 3)
    assert(scaled_offset(2) == 106)
    assert(scaled_offset(5) == 115)
}
"#;
    let c_src = assert_differential_tests_pass("arith_loops_rec", src);
    assert!(
        !c_src.contains("faro_rc_")
            && !c_src.contains("faro_dup_")
            && !c_src.contains("faro_str_drop")
            && !c_src.contains("faro_drop_Faro"),
        "pure Copy program must emit zero RC calls"
    );
}

#[test]
fn diff_structs_enums_match_tuples_arrays_option_and_inout() {
    let src = r#"
@repr(C)
pub struct Header {
    pub magic: u32,
    pub version: u16,
    pub flags: u16,
}

pub struct Point {
    pub x: i64,
    pub y: i64,
}

pub enum Color {
    Red,
    Green,
    Blue,
}

pub enum Shape {
    Unit,
    Circle(i64),
    Rect(i64, i64),
    Square(i64),
}

fn color_code(c: Color) -> i64 {
    match c {
        Color.Red => return 10,
        Color.Green => return 20,
        Color.Blue => return 30,
    }
}

fn shape_area(s: Shape) -> i64 {
    match s {
        Shape.Unit => return 0,
        Shape.Circle(r) => return r * r * 3,
        Shape.Rect(w, h) => return w * h,
        Shape.Square(side) => return side * side,
    }
}

fn translate(inout p: Point, dx: i64, dy: i64) {
    p.x = p.x + dx
    p.y = p.y + dy
}

fn inc_scalar(inout v: i64, delta: i64) {
    v = v + delta
}

fn find_even(x: i64) -> Option<i64> {
    if x % 2 == 0 {
        return Some(x / 2)
    }
    return None
}

@test
fn test_structs_and_inout() {
    let h = Header(magic: 0x1234, version: 1, flags: 2)
    assert(h.magic == 0x1234)
    assert(h.version == 1)

    let mut p = Point(x: 3, y: 4)
    translate(inout p, 5, -2)
    assert(p.x == 8)
    assert(p.y == 2)

    let mut n: i64 = 10
    inc_scalar(inout n, 7)
    assert(n == 17)
}

@test
fn test_enums_and_match() {
    assert(color_code(Color.Red) == 10)
    assert(color_code(Color.Green) == 20)
    assert(color_code(Color.Blue) == 30)

    assert(shape_area(Shape.Unit) == 0)
    assert(shape_area(Shape.Circle(4)) == 48)
    assert(shape_area(Shape.Rect(5, 6)) == 30)
    assert(shape_area(Shape.Square(7)) == 49)

    let s1 = Shape.Rect(3, 4)
    let s2 = Shape.Rect(3, 4)
    let s3 = Shape.Square(3)
    assert(s1 == s2)
    assert(s1 != s3)
}

@test
fn test_tuples_arrays_and_options() {
    let pair: (i64, bool) = (42, true)
    let (a, ok) = pair
    assert(a == 42)
    assert(ok)

    let arr: [i64; 4] = [10, 20, 30, 40]
    let mut sum: i64 = 0
    let zero_u: usize = 0
    let four_u: usize = 4
    for i in zero_u..four_u {
        sum = sum + arr[i]
    }
    assert(sum == 100)

    let rep: [i64; 3] = [7; 3]
    assert(rep[0] + rep[1] + rep[2] == 21)

    let o1 = find_even(12)
    let o2 = find_even(7)
    assert(o1 == Some(6))
    assert(o2 == None)
    match o1 {
        Some(v) => assert(v == 6),
        None => assert(false),
    }
    match o2 {
        Some(_) => assert(false),
        None => assert(true),
    }
}
"#;
    let c_src = assert_differential_tests_pass("aggregates_enums_inout", src);
    assert!(
        !c_src.contains("faro_rc_")
            && !c_src.contains("faro_dup_")
            && !c_src.contains("faro_str_drop")
            && !c_src.contains("faro_drop_Faro"),
        "pure Copy aggregate program must emit zero RC calls"
    );
}

#[test]
fn diff_string_ownership_and_perceus_rc() {
    let src = r#"
pub struct Packet {
    pub id: i64,
    pub label: String,
}

pub enum Msg {
    Empty,
    Text(String),
    Tagged(i64, String),
}

fn take_and_check(take s: String, expected: String) -> bool {
    return s == expected
}

fn borrow_eq(s: String, expected: String) -> bool {
    return s == expected
}

pub fn make_pair(take s: String) -> (String, String) uses [Alloc] {
    return (s, s)
}

pub fn branch_pick(flag: bool, take a: String, take b: String) -> String uses [Alloc] {
    if flag {
        return a
    }
    return b
}

pub fn overwrite_field(inout p: Packet, take next_label: String) uses [Alloc] {
    p.label = next_label
}

pub fn extract_label(take p: Packet) -> String uses [Alloc] {
    return p.label
}

pub fn opt_greet(flag: bool) -> Option<String> uses [Alloc] {
    if flag {
        return Some("hello")
    }
    return None
}

@test
pub fn test_string_rc_and_ownership() uses [Alloc] {
    let s: String = "alpha"
    assert(borrow_eq(s, "alpha"))
    assert(borrow_eq(s, "alpha"))
    assert(take_and_check(s, "alpha"))

    let p = make_pair("dup_me")
    let (p0, p1) = p
    assert(p0 == "dup_me")
    assert(p1 == "dup_me")

    let chosen = branch_pick(true, "yes", "no")
    assert(chosen == "yes")

    let mut pkt = Packet(id: 1, label: "init")
    overwrite_field(inout pkt, "updated")
    assert(pkt.label == "updated")
    let lbl = extract_label(pkt)
    assert(lbl == "updated")

    let mut x: String = "first"
    x = "second"
    assert(x == "second")

    let os = opt_greet(true)
    match os {
        Some(v) => assert(v == "hello"),
        None => assert(false),
    }

    let m = Msg.Tagged(7, "msg_body")
    match m {
        Msg.Empty => assert(false),
        Msg.Text(_) => assert(false),
        Msg.Tagged(code, body) => {
            assert(code == 7)
            assert(body == "msg_body")
        }
    }

    let arr: [String; 2] = ["repeat"; 2]
    assert(arr[0] == "repeat")
    assert(arr[1] == "repeat")
}
"#;
    let c_src = assert_differential_tests_pass("string_rc_ownership", src);
    assert!(
        c_src.contains("faro_str_dup") && c_src.contains("faro_str_drop"),
        "String ownership test should emit Perceus dup/drop calls:\n{c_src}"
    );
    assert!(
        c_src.contains("faro_drop_FaroT_Packet"),
        "Packet composite drop helper should be emitted:\n{c_src}"
    );
}

#[test]
fn diff_overflow_and_bounds_traps_exit_101() {
    // 1. Signed integer overflow trap parity
    let overflow_src = r#"
@test
fn test_overflow_trap() {
    let x: i64 = 9223372036854775807
    let y: i64 = 1
    let z: i64 = x + y
    assert(z > 0)
}
"#;
    let overflow_mir = lower_faro_src("overflow_trap", overflow_src);
    let mut interp = Interpreter::new(overflow_mir.clone(), RuntimeConfig::default());
    let report = interp.run_tests(None);
    assert_eq!(report.passed, 0);
    assert_eq!(report.failed, 1);

    let (c_src, out) = compile_and_run_c11(
        "overflow_trap",
        &overflow_mir,
        &CodegenOptions {
            emit_main: false,
            emit_tests: true,
            check_leaks: true,
        },
    );
    assert_eq!(
        out.status.code(),
        Some(101),
        "expected trap exit code 101 on overflow, got {:?}\nstderr: {}\nC:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr),
        c_src
    );

    // 2. Out-of-bounds array index trap parity
    let oob_src = r#"
@test
fn test_oob_trap() {
    let arr: [i64; 3] = [1, 2, 3]
    let mut idx: usize = 3
    let val: i64 = arr[idx]
    assert(val == 0)
}
"#;
    let oob_mir = lower_faro_src("oob_trap", oob_src);
    let mut oob_interp = Interpreter::new(oob_mir.clone(), RuntimeConfig::default());
    let oob_report = oob_interp.run_tests(None);
    assert_eq!(oob_report.passed, 0);
    assert_eq!(oob_report.failed, 1);

    let (oob_c, oob_out) = compile_and_run_c11(
        "oob_trap",
        &oob_mir,
        &CodegenOptions {
            emit_main: false,
            emit_tests: true,
            check_leaks: true,
        },
    );
    assert_eq!(
        oob_out.status.code(),
        Some(101),
        "expected trap exit code 101 on array OOB, got {:?}\nstderr: {}\nC:\n{}",
        oob_out.status.code(),
        String::from_utf8_lossy(&oob_out.stderr),
        oob_c
    );
}

#[test]
fn diff_entry_main_static_mut_floats_chars_and_unsupported_errors() {
    let src = r#"
static mut ACCUM: i64 = 10

fn classify_char(c: char) -> i64 {
    match c {
        'a' => return 1,
        'z' => return 2,
        _ => return 0,
    }
}

pub fn main() uses [RawMem] {
    unsafe {
        ACCUM = ACCUM + 32
        assert(ACCUM == 42)
    }

    let x: f64 = 7.5
    let y: f64 = 2.5
    assert(x + y > 9.99 && x + y < 10.01)
    assert(x - y > 4.99 && x - y < 5.01)
    assert(x * y > 18.74 && x * y < 18.76)
    assert(x / y > 2.99 && x / y < 3.01)
    assert(-x < 0.0)

    assert(classify_char('a') == 1)
    assert(classify_char('z') == 2)
    assert(classify_char('m') == 0)

    let s: String = "abc"
    assert(s == "abc")
    assert(s != "abd")
}
"#;
    let mir = lower_faro_src("entry_main_static_mut", src);
    let mut interp = Interpreter::new(mir.clone(), RuntimeConfig::default());
    let outcome = interp.run_main().expect("faro-mir run_main");
    assert!(matches!(outcome, faro_mir::EvalOutcome::Return(_)));

    let (c_src, out) =
        compile_and_run_c11("entry_main_static_mut", &mir, &CodegenOptions::default());
    assert_eq!(
        out.status.code(),
        Some(0),
        "entry_main native binary failed: {}\nC:\n{}",
        String::from_utf8_lossy(&out.stderr),
        c_src
    );

    // Unsupported Task 2/3 constructs return clean Err(...) rather than panicking.
    let fallible_mir = lower_faro_src(
        "fallible_err",
        r#"
pub enum E { Boom }
pub fn may_fail() -> i64 ! E {
    fail E.Boom
}
"#,
    );
    let err = emit_c11(&fallible_mir, &CodegenOptions::default()).unwrap_err();
    assert!(err.contains("fallible"), "unexpected err: {err}");
}

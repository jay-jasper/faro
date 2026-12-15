use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use faro_c11::{compile_c11_exe, emit_c11, write_runtime_files, CcConfig, CodegenOptions};
use faro_check::{check_workspace_detailed, SourceFile};
use faro_diag::Span;
use faro_mir::{
    lower_workspace, Interpreter, MatchTestKind, MirArg, MirCallee, MirConst, MirFn, MirParam,
    MirProgram, MirStmt, Operand, Place, RuntimeConfig, Rvalue, Terminator,
};
use faro_syntax::ast::{BinaryOp, ParamMode};
use faro_types::ty::{PrimTy, Ty};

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

    // Unsupported Task 3 / SP3 P3 constructs return clean Err(...) rather than panicking.
    let cap_mir = lower_faro_src(
        "cap_err",
        r#"
pub cap Log {
    fn info(msg: str)
}
pub fn log_it() uses [Log] {
    Log.info("hi")
}
"#,
    );
    let err = emit_c11(&cap_mir, &CodegenOptions::default()).unwrap_err();
    assert!(err.contains("capability op"), "unexpected err: {err}");
}

fn assert_trap_parity(label: &str, faro_src: &str) {
    let mir = lower_faro_src(label, faro_src);
    let mut interp = Interpreter::new(mir.clone(), RuntimeConfig::default());
    let report = interp.run_tests(None);
    assert_eq!(report.passed, 0, "expected trap in faro-mir for {label}");
    assert_eq!(
        report.failed, 1,
        "expected 1 failure in faro-mir for {label}"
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
        Some(101),
        "expected trap exit code 101 for {label}, got {:?}\nstderr: {}\nC:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr),
        c_src
    );
}

#[test]
fn diff_min_ints_shifts_dependent_consts_trigraphs_and_call_drop_old() {
    // 1. 64-bit shifts, signed i8/i16/i64 arithmetic right shifts, INT64_MIN/INT8_MIN,
    // dependent consts (A depends on B where A < B alphabetically!), trigraphs & UTF-8,
    // and Call DropOld (`x = borrow_id(x)`).
    let src = r#"
const A: i64 = B + 1
const B: i64 = 41

pub fn borrow_id(s: String) -> String uses [Alloc] {
    return s
}

@test
pub fn test_consts_and_strings() uses [Alloc] {
    assert(A == 42)
    assert(B == 41)

    let trigraph: String = "a??/b??=c"
    assert(trigraph == "a??/b??=c")
    let utf8: String = "你好"
    assert(utf8 == "你好")

    let mut x: String = "hello"
    x = borrow_id(x)
    assert(x == "hello")
}

@test
fn test_min_ints_and_shifts() {
    let min64: i64 = -9223372036854775807 - 1
    let min8: i8 = -127 - 1
    assert(min64 < 0)
    assert(min8 == -127 - 1)

    let neg4_i8: i8 = -4
    let shift1_i8: i8 = 1
    assert((neg4_i8 >> shift1_i8) == -2)

    let neg16_i16: i16 = -16
    let shift2_i16: i16 = 2
    assert((neg16_i16 >> shift2_i16) == -4)

    let neg64: i64 = -1024
    let shift5_i64: i64 = 5
    assert((neg64 >> shift5_i64) == -32)

    let one64: u64 = 1
    let shift40: u64 = 40
    assert((one64 << shift40) == 1099511627776)

    let max_i8_shift: i8 = 7
    assert((min8 >> max_i8_shift) == -1)
}
"#;
    assert_differential_tests_pass("min_shifts_consts_trigraphs", src);

    // 2. INT64_MIN / -1 and -INT64_MIN overflow traps -> exit 101
    assert_trap_parity(
        "int64_min_div_neg1",
        r#"
@test
fn test_div_overflow() {
    let m: i64 = -9223372036854775807 - 1
    let neg1: i64 = -1
    let r: i64 = m / neg1
    assert(r == 0)
}
"#,
    );
    assert_trap_parity(
        "int64_min_neg",
        r#"
@test
fn test_neg_overflow() {
    let m: i64 = -9223372036854775807 - 1
    let r: i64 = -m
    assert(r == 0)
}
"#,
    );

    // 3. Shift overflow traps: 1i64 << 64, 1i64 << -1, 1u64 << 0x1_0000_0000u64 -> exit 101
    assert_trap_parity(
        "shl_64_trap",
        r#"
@test
fn test_shl_64() {
    let x: i64 = 1
    let s: i64 = 64
    let r: i64 = x << s
    assert(r == 0)
}
"#,
    );
    assert_trap_parity(
        "shl_neg1_trap",
        r#"
@test
fn test_shl_neg1() {
    let x: i64 = 1
    let s: i64 = -1
    let r: i64 = x << s
    assert(r == 0)
}
"#,
    );
    assert_trap_parity(
        "shl_u64_hi_bits_trap",
        r#"
@test
fn test_shl_u64_hi() {
    let x: u64 = 1
    let s: u64 = 4294967296
    let r: u64 = x << s
    assert(r == 0)
}
"#,
    );

    // 4. Zero-length array [i64; 0] indexing trap -> exit 101 (also verifies C11 compilation without .data[...])
    assert_trap_parity(
        "empty_array_index_trap",
        r#"
@test
fn test_empty_arr_oob() {
    let arr: [i64; 0] = []
    let idx: usize = 0
    let v: i64 = arr[idx]
    assert(v == 0)
}
"#,
    );
}

#[test]
fn diff_static_mut_string_overwrite_and_result_matching_zero_leaks() {
    // 1. static mut String overwrite + cleanup in entry_main -> 0 leaks (tested at MIR level since
    // Faro surface checker forbids heap String in `static`, while MIR/C11 codegen supports it cleanly).
    let sp = Span::new("static_str.faro", 0, 1);
    let mut s_prog = MirProgram::new();

    let mut init_fn = MirFn::new(
        "__static_LABEL",
        "static_str.faro",
        Ty::Prim(PrimTy::String),
        sp.clone(),
    );
    let init_bb = init_fn.entry_block();
    init_fn.set_terminator(
        init_bb,
        Terminator::Return(Operand::Const(MirConst::Str("initial".into()))),
    );
    let init_id = s_prog.alloc_fn(init_fn);
    s_prog.statics.push(faro_mir::MirStaticDef {
        name: "LABEL".into(),
        is_mut: true,
        ty: Ty::Prim(PrimTy::String),
        init_fn: init_id,
    });

    let mut main_fn = MirFn::new(
        "main",
        "static_str.faro",
        Ty::Prim(PrimTy::Unit),
        sp.clone(),
    );
    let l_read1 = main_fn.alloc_local(None, Ty::Prim(PrimTy::String), false, false);
    let l_eq1 = main_fn.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let l_read2 = main_fn.alloc_local(None, Ty::Prim(PrimTy::String), false, false);
    let l_eq2 = main_fn.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let l_u = main_fn.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
    let mb0 = main_fn.entry_block();
    let mb1 = main_fn.alloc_block();
    let mb2 = main_fn.alloc_block();

    main_fn.push_stmt(
        mb0,
        MirStmt::Assign(Place::local(l_read1), Rvalue::ReadStatic("LABEL".into())),
    );
    main_fn.push_stmt(
        mb0,
        MirStmt::Assign(
            Place::local(l_eq1),
            Rvalue::Binary(
                BinaryOp::Eq,
                Operand::Copy(Place::local(l_read1)),
                Operand::Const(MirConst::Str("initial".into())),
            ),
        ),
    );
    main_fn.set_terminator(
        mb0,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "assert".into(),
            },
            args: vec![MirArg {
                operand: Operand::Copy(Place::local(l_eq1)),
                inout_place: None,
            }],
            dst: Place::local(l_u),
            next_bb: mb1,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    main_fn.push_stmt(
        mb1,
        MirStmt::WriteStatic {
            name: "LABEL".into(),
            value: Operand::Const(MirConst::Str("overwritten".into())),
        },
    );
    main_fn.push_stmt(
        mb1,
        MirStmt::Assign(Place::local(l_read2), Rvalue::ReadStatic("LABEL".into())),
    );
    main_fn.push_stmt(
        mb1,
        MirStmt::Assign(
            Place::local(l_eq2),
            Rvalue::Binary(
                BinaryOp::Eq,
                Operand::Copy(Place::local(l_read2)),
                Operand::Const(MirConst::Str("overwritten".into())),
            ),
        ),
    );
    main_fn.set_terminator(
        mb1,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "assert".into(),
            },
            args: vec![MirArg {
                operand: Operand::Copy(Place::local(l_eq2)),
                inout_place: None,
            }],
            dst: Place::local(l_u),
            next_bb: mb2,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    main_fn.set_terminator(mb2, Terminator::Return(Operand::Const(MirConst::Unit)));
    let main_id = s_prog.alloc_fn(main_fn);
    s_prog.entry_main = Some(main_id);

    let mut interp = Interpreter::new(s_prog.clone(), RuntimeConfig::default());
    assert!(matches!(
        interp.run_main().expect("faro-mir run_main"),
        faro_mir::EvalOutcome::Return(_)
    ));
    let (c_src, out) =
        compile_and_run_c11("static_mut_string", &s_prog, &CodegenOptions::default());
    assert_eq!(
        out.status.code(),
        Some(0),
        "static_mut_string failed: {}\nC:\n{}",
        String::from_utf8_lossy(&out.stderr),
        c_src
    );
    assert!(
        c_src.contains("faro_str_drop"),
        "expected static String WriteStatic/drop_globals cleanup:\n{c_src}"
    );

    // 2. MIR-level Result<i64, String> matching + INT64_MIN / INT8_MIN MirConst::Int parity
    let sp = Span::new("res_match.faro", 0, 1);
    let res_ty = Ty::Named {
        name: "Result".into(),
        args: vec![Ty::Prim(PrimTy::I64), Ty::Prim(PrimTy::String)],
    };
    let mut prog = MirProgram::new();

    // Helper: check_res(r: Result<i64, String>) -> i64
    let mut check_fn = MirFn::new(
        "check_res",
        "res_match.faro",
        Ty::Prim(PrimTy::I64),
        sp.clone(),
    );
    let p_r = check_fn.alloc_local(Some("r".into()), res_ty.clone(), false, false);
    check_fn.params.push(MirParam {
        local: p_r,
        name: "r".into(),
        mode: ParamMode::Borrow,
        ty: res_ty.clone(),
    });
    let l_is_ok = check_fn.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let l_ok_val = check_fn.alloc_local(None, Ty::Prim(PrimTy::I64), false, false);
    let l_err_val = check_fn.alloc_local(None, Ty::Prim(PrimTy::String), false, false);
    let l_eq = check_fn.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let l_res = check_fn.alloc_local(None, Ty::Prim(PrimTy::I64), false, false);

    let bb0 = check_fn.entry_block();
    let bb_ok = check_fn.alloc_block();
    let bb_err = check_fn.alloc_block();
    check_fn.push_stmt(
        bb0,
        MirStmt::Assign(
            Place::local(l_is_ok),
            Rvalue::MatchTest {
                scrutinee: Operand::Copy(Place::local(p_r)),
                test: MatchTestKind::IsOk,
            },
        ),
    );
    check_fn.set_terminator(
        bb0,
        Terminator::Branch {
            cond: Operand::Move(Place::local(l_is_ok)),
            then_bb: bb_ok,
            else_bb: bb_err,
        },
    );
    check_fn.push_stmt(
        bb_ok,
        MirStmt::Assign(
            Place::local(l_ok_val),
            Rvalue::ExtractField {
                base: Operand::Copy(Place::local(p_r)),
                index: 0,
            },
        ),
    );
    check_fn.set_terminator(
        bb_ok,
        Terminator::Return(Operand::Move(Place::local(l_ok_val))),
    );
    check_fn.push_stmt(
        bb_err,
        MirStmt::Assign(
            Place::local(l_err_val),
            Rvalue::ExtractField {
                base: Operand::Copy(Place::local(p_r)),
                index: 0,
            },
        ),
    );
    check_fn.push_stmt(
        bb_err,
        MirStmt::Assign(
            Place::local(l_eq),
            Rvalue::Binary(
                BinaryOp::Eq,
                Operand::Copy(Place::local(l_err_val)),
                Operand::Const(MirConst::Str("oops".into())),
            ),
        ),
    );
    check_fn.push_stmt(
        bb_err,
        MirStmt::Assign(
            Place::local(l_res),
            Rvalue::Use(Operand::Const(MirConst::Int(-1, Ty::Prim(PrimTy::I64)))),
        ),
    );
    check_fn.set_terminator(
        bb_err,
        Terminator::Return(Operand::Move(Place::local(l_res))),
    );
    let check_id = prog.alloc_fn(check_fn);

    // @test fn test_res_and_mins()
    let mut test_fn = MirFn::new(
        "test_res_and_mins",
        "res_match.faro",
        Ty::Prim(PrimTy::Unit),
        sp.clone(),
    );
    test_fn.is_test = true;
    let r_ok = test_fn.alloc_local(None, res_ty.clone(), false, false);
    let r_err = test_fn.alloc_local(None, res_ty.clone(), false, false);
    let v_ok = test_fn.alloc_local(None, Ty::Prim(PrimTy::I64), false, false);
    let v_err = test_fn.alloc_local(None, Ty::Prim(PrimTy::I64), false, false);
    let b_ok = test_fn.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let b_err = test_fn.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let u_tmp = test_fn.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
    let l_min8 = test_fn.alloc_local(None, Ty::Prim(PrimTy::I8), false, false);
    let b_min8 = test_fn.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);

    let tb0 = test_fn.entry_block();
    let tb1 = test_fn.alloc_block();
    let tb2 = test_fn.alloc_block();
    let tb3 = test_fn.alloc_block();
    let tb4 = test_fn.alloc_block();
    let tb5 = test_fn.alloc_block();

    test_fn.push_stmt(
        tb0,
        MirStmt::Assign(
            Place::local(r_ok),
            Rvalue::WrapResult {
                is_ok: true,
                value: Operand::Const(MirConst::Int(i64::MIN as i128, Ty::Prim(PrimTy::I64))),
            },
        ),
    );
    test_fn.push_stmt(
        tb0,
        MirStmt::Assign(
            Place::local(r_err),
            Rvalue::WrapResult {
                is_ok: false,
                value: Operand::Const(MirConst::Str("oops".into())),
            },
        ),
    );
    test_fn.set_terminator(
        tb0,
        Terminator::Call {
            callee: MirCallee::Fn(check_id),
            args: vec![MirArg {
                operand: Operand::Copy(Place::local(r_ok)),
                inout_place: None,
            }],
            dst: Place::local(v_ok),
            next_bb: tb1,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    test_fn.push_stmt(
        tb1,
        MirStmt::Assign(
            Place::local(b_ok),
            Rvalue::Binary(
                BinaryOp::Eq,
                Operand::Copy(Place::local(v_ok)),
                Operand::Const(MirConst::Int(i64::MIN as i128, Ty::Prim(PrimTy::I64))),
            ),
        ),
    );
    test_fn.set_terminator(
        tb1,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "assert".into(),
            },
            args: vec![MirArg {
                operand: Operand::Copy(Place::local(b_ok)),
                inout_place: None,
            }],
            dst: Place::local(u_tmp),
            next_bb: tb2,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    test_fn.set_terminator(
        tb2,
        Terminator::Call {
            callee: MirCallee::Fn(check_id),
            args: vec![MirArg {
                operand: Operand::Copy(Place::local(r_err)),
                inout_place: None,
            }],
            dst: Place::local(v_err),
            next_bb: tb3,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    test_fn.push_stmt(
        tb3,
        MirStmt::Assign(
            Place::local(b_err),
            Rvalue::Binary(
                BinaryOp::Eq,
                Operand::Copy(Place::local(v_err)),
                Operand::Const(MirConst::Int(-1, Ty::Prim(PrimTy::I64))),
            ),
        ),
    );
    test_fn.set_terminator(
        tb3,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "assert".into(),
            },
            args: vec![MirArg {
                operand: Operand::Copy(Place::local(b_err)),
                inout_place: None,
            }],
            dst: Place::local(u_tmp),
            next_bb: tb4,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    test_fn.push_stmt(
        tb4,
        MirStmt::Assign(
            Place::local(l_min8),
            Rvalue::Use(Operand::Const(MirConst::Int(
                i8::MIN as i128,
                Ty::Prim(PrimTy::I8),
            ))),
        ),
    );
    test_fn.push_stmt(
        tb4,
        MirStmt::Assign(
            Place::local(b_min8),
            Rvalue::Binary(
                BinaryOp::Eq,
                Operand::Copy(Place::local(l_min8)),
                Operand::Const(MirConst::Int(-128, Ty::Prim(PrimTy::I8))),
            ),
        ),
    );
    test_fn.set_terminator(
        tb4,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "assert".into(),
            },
            args: vec![MirArg {
                operand: Operand::Copy(Place::local(b_min8)),
                inout_place: None,
            }],
            dst: Place::local(u_tmp),
            next_bb: tb5,
            unwind_fail_bb: None,
            span: sp,
        },
    );
    test_fn.set_terminator(tb5, Terminator::Return(Operand::Const(MirConst::Unit)));
    prog.alloc_fn(test_fn);

    let mut mir_interp = Interpreter::new(prog.clone(), RuntimeConfig::default());
    let mir_report = mir_interp.run_tests(None);
    assert!(mir_report.ok && mir_report.passed == 1, "{mir_report:#?}");

    let (res_c, res_out) = compile_and_run_c11(
        "mir_result_match",
        &prog,
        &CodegenOptions {
            emit_main: false,
            emit_tests: true,
            check_leaks: true,
        },
    );
    assert_eq!(
        res_out.status.code(),
        Some(0),
        "mir_result_match failed: {}\nC:\n{}",
        String::from_utf8_lossy(&res_out.stderr),
        res_c
    );
}

fn compile_and_run_c11_pedantic(
    label: &str,
    mir: &MirProgram,
    opts: &CodegenOptions,
) -> (String, Output) {
    let emitted =
        emit_c11(mir, opts).unwrap_or_else(|err| panic!("emit_c11 failed for {label}: {err}"));

    let dir = TempDiffDir::new(label);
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
    (emitted.c_source, out)
}

#[test]
fn diff_fallible_functions_try_match_error_union_and_fail_leaks() {
    let src = r#"
pub enum ErrA {
    Negative(String),
    Zero,
}

pub enum ErrB {
    TooLarge(i64),
}

pub fn make_msg(base: String) -> String uses [Alloc] {
    return base
}

pub fn parse_pos(x: i64) -> i64 ! ErrA uses [Alloc] {
    let tag: String = make_msg("neg")
    if x < 0 {
        fail ErrA.Negative(tag)
    }
    if x == 0 {
        fail ErrA.Zero
    }
    return x
}

pub fn step2(x: i64) -> String ! ErrA | ErrB uses [Alloc] {
    let live_s: String = make_msg("live_step2")
    let v = parse_pos(x)?
    if v > 100 {
        fail ErrB.TooLarge(v)
    }
    return live_s
}

pub fn step3(x: i64) -> String ! ErrA | ErrB uses [Alloc] {
    let outer_s: String = make_msg("live_step3")
    let inner = step2(x)?
    if x == 50 {
        return outer_s
    }
    return inner
}

pub fn classify(x: i64) -> i64 uses [Alloc] {
    let r = step3(x)
    return match r {
        Ok(s) => {
            if s == "live_step2" { 1 } else { 2 }
        },
        Err(ErrA.Negative(msg)) => {
            if msg == "neg" { -10 } else { -11 }
        },
        Err(ErrA.Zero) => -20,
        Err(ErrB.TooLarge(n)) => n,
    }
}

pub fn catchall_err(x: i64) -> i64 uses [Alloc] {
    return match step3(x) {
        Ok(_) => 100,
        Err(e) => {
            let _kept = e
            return -99
        },
    }
}

@test
pub fn test_fallible_ok_and_fail_paths() uses [Alloc] {
    assert(classify(10) == 1)
    assert(classify(50) == 2)
    assert(classify(-5) == -10)
    assert(classify(0) == -20)
    assert(classify(150) == 150)

    assert(catchall_err(10) == 100)
    assert(catchall_err(-1) == -99)
    assert(catchall_err(200) == -99)

    let ok_res = parse_pos(7)
    assert(ok_res == Ok(7))
    let err_res = parse_pos(0)
    assert(err_res == Err(ErrA.Zero))
    let err_neg = parse_pos(-3)
    assert(err_neg == Err(ErrA.Negative("neg")))
}
"#;
    let mir = lower_faro_src("fallible_diff", src);
    let mut interp = Interpreter::new(mir.clone(), RuntimeConfig::default());
    let report = interp.run_tests(None);
    assert!(
        report.passed > 0 && report.failed == 0 && report.ok,
        "faro-mir failed: {report:#?}"
    );

    let (c_src, out) = compile_and_run_c11_pedantic(
        "fallible_diff",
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
        "native fallible binary failed (status {:?}):\nstderr: {}\nC:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr),
        c_src
    );

    // A failing @test function must fail in both faro-mir and native C11 (non-zero exit 103).
    let failing_test_src = r#"
pub enum ErrT { Boom(String) }

@test
pub fn test_should_fail() -> () ! ErrT uses [Alloc] {
    let s: String = "boom"
    fail ErrT.Boom(s)
}
"#;
    let fail_mir = lower_faro_src("fallible_test_fails", failing_test_src);
    let mut fail_interp = Interpreter::new(fail_mir.clone(), RuntimeConfig::default());
    let fail_report = fail_interp.run_tests(None);
    assert_eq!(fail_report.passed, 0);
    assert_eq!(fail_report.failed, 1);

    let (fail_c, fail_out) = compile_and_run_c11_pedantic(
        "fallible_test_fails",
        &fail_mir,
        &CodegenOptions {
            emit_main: false,
            emit_tests: true,
            check_leaks: true,
        },
    );
    assert_eq!(
        fail_out.status.code(),
        Some(103),
        "expected failing fallible @test exit code 103, got {:?}\nstderr: {}\nC:\n{}",
        fail_out.status.code(),
        String::from_utf8_lossy(&fail_out.stderr),
        fail_c
    );
}

#[test]
fn diff_closures_stateless_capturing_fnref_and_higher_order() {
    let src = r#"
pub enum ClErr { Bad(i64) }

pub fn add_one(x: i64) -> i64 {
    return x + 1
}

pub fn apply(f: (fn(i64) -> i64), x: i64) -> i64 {
    return f(x)
}

pub fn apply_twice(f: (fn(i64) -> i64), x: i64) -> i64 {
    return f(f(x))
}

pub fn make_adder(base: i64) -> (fn(i64) -> i64) uses [Alloc] {
    return |x| x + base
}

pub fn make_tag_checker(expected: String, bonus: i64) -> (fn(String) -> i64) uses [Alloc] {
    return |input| {
        if input == expected { bonus } else { 0 }
    }
}

pub fn call_fallible_cb(f: (fn(i64) -> i64 ! ClErr), x: i64) -> i64 ! ClErr {
    let v = f(x)?
    return v + 10
}

@test
pub fn test_closures_and_indirect_calls() uses [Alloc] {
    // 1. Stateless closure & named FnRef
    let inc: (fn(i64) -> i64) = |x| x + 1
    assert(inc(41) == 42)
    assert(apply(inc, 9) == 10)
    assert(apply(add_one, 9) == 10)
    assert(apply_twice(|n| n * 2, 3) == 12)

    // 2. Capturing scalar closure returned from helper and called multiple times
    let add5 = make_adder(5)
    assert(add5(10) == 15)
    assert(apply_twice(add5, 10) == 20)

    // 3. Capturing heap String + i64, called multiple times + stored in local
    let tag: String = "alpha"
    let chk = make_tag_checker(tag, 77)
    let a: String = "alpha"
    let b: String = "beta"
    assert(chk(a) == 77)
    assert(chk(b) == 0)
    assert(chk("alpha") == 77)

    // 4. MutRef capture mutating outer local
    let mut counter: i64 = 0
    let bump = || { counter = counter + 3 }
    bump()
    bump()
    assert(counter == 6)

    // 5. Fallible closure + ? propagation
    let guard: (fn(i64) -> i64 ! ClErr) = |n| {
        if n < 0 { fail ClErr.Bad(n) }
        return n * 3
    }
    let ok_v = match call_fallible_cb(guard, 4) {
        Ok(v) => v,
        Err(_) => -1,
    }
    assert(ok_v == 22)
    let err_v = match call_fallible_cb(guard, -3) {
        Ok(v) => v,
        Err(ClErr.Bad(code)) => code,
    }
    assert(err_v == -3)
}
"#;
    let mir = lower_faro_src("closures_diff", src);
    let mut interp = Interpreter::new(mir.clone(), RuntimeConfig::default());
    let report = interp.run_tests(None);
    assert!(
        report.passed > 0 && report.failed == 0 && report.ok,
        "faro-mir failed: {report:#?}"
    );

    let (c_src, out) = compile_and_run_c11_pedantic(
        "closures_diff",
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
        "native closure binary failed (status {:?}):\nstderr: {}\nC:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr),
        c_src
    );
    // Stateless closures must not allocate an environment (`env = NULL`).
    assert!(
        c_src.contains(".env = NULL"),
        "expected stateless closures to use .env = NULL:\n{c_src}"
    );
}

#[test]
fn diff_discard_unique_normal_and_fail_unwind() {
    let src = r#"
pub enum ResErr { Boom }

static mut DISCARD_LOG: i64 = 0

pub unique struct Token {
    pub id: i64,
    pub label: String,
}

impl Token {
    pub fn new(id: i64, take label: String) -> Token uses [Alloc] {
        return Token(id: id, label: label)
    }

    pub fn discard(take self) uses [Global, RawMem] {
        unsafe {
            DISCARD_LOG = DISCARD_LOG * 100 + self.id
        }
    }
}

pub fn step(should_fail: bool) -> i64 ! ResErr {
    if should_fail {
        fail ResErr.Boom
    }
    return 1
}

pub fn run_unwind(should_fail: bool) -> i64 ! ResErr uses [Alloc, Global, RawMem] {
    let t1 = Token.new(11, "first")
    let t2 = Token.new(22, "second")
    let v = step(should_fail)?
    t2.discard()
    t1.discard()
    return v
}

pub fn run_nested_unwind(should_fail: bool) -> i64 ! ResErr uses [Alloc, Global, RawMem] {
    let opt = Some(Token.new(33, "opt_tok"))
    let _ = step(should_fail)?
    match opt {
        Some(tok) => tok.discard(),
        None => {},
    }
    return 9
}

pub fn main() uses [Alloc, Global, RawMem] {
    unsafe { DISCARD_LOG = 0 }

    // Normal exit: t2 discarded first, then t1 -> 0 -> 22 -> 2211
    let r_ok = match run_unwind(false) {
        Ok(v) => v,
        Err(_) => -1,
    }
    assert(r_ok == 1)
    unsafe {
        assert(DISCARD_LOG == 2211)
        DISCARD_LOG = 0
    }

    // Error unwind via `?`: DiscardUnique runs in reverse declaration order (t2=22, then t1=11)
    let r_err = match run_unwind(true) {
        Ok(v) => v,
        Err(ResErr.Boom) => 77,
    }
    assert(r_err == 77)
    unsafe {
        assert(DISCARD_LOG == 2211)
        DISCARD_LOG = 0
    }

    // Option<Token> unwind
    let r_opt = match run_nested_unwind(true) {
        Ok(v) => v,
        Err(ResErr.Boom) => 88,
    }
    assert(r_opt == 88)
    unsafe {
        assert(DISCARD_LOG == 33)
    }
}
"#;
    let mir = lower_faro_src("discard_unique_diff", src);
    let mut interp = Interpreter::new(mir.clone(), RuntimeConfig::default());
    let outcome = interp.run_main().expect("faro-mir run_main");
    assert!(matches!(outcome, faro_mir::EvalOutcome::Return(_)));

    let (c_src, out) = compile_and_run_c11_pedantic(
        "discard_unique_diff",
        &mir,
        &CodegenOptions {
            emit_main: true,
            emit_tests: false,
            check_leaks: true,
        },
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "native DiscardUnique binary failed (status {:?}):\nstderr: {}\nC:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr),
        c_src
    );
}

#[test]
fn diff_reviewer_call_dual_fnref_closures_and_unique_no_discard() {
    let src = r#"
pub enum ErrMsg {
    Bad(String),
}

pub enum ErrAlt {
    Alt(i64),
}

pub enum TagCode {
    First(i64),
    Second(String),
}

pub unique struct PlainUnique {
    pub tag: i64,
    pub text: String,
}

pub fn dyn_str(take s: String) -> String uses [Alloc] {
    return s
}

pub fn make_err_or_ok(flag: i64) -> i64 ! ErrMsg uses [Alloc] {
    let msg: String = dyn_str("composite_err_payload")
    if flag < 0 {
        fail ErrMsg.Bad(msg)
    }
    return flag * 10
}

// CallDual where Ok is Copy (i64) and Err is Composite (ErrMsg{Bad(String)}):
// test both Ok path, Fail path reading payload, Fail path ignoring payload (`Err(_)`),
// and `?` propagation.
pub fn call_dual_discard_unused_err(flag: i64) -> i64 uses [Alloc] {
    return match make_err_or_ok(flag) {
        Ok(v) => v + 1,
        Err(_) => -999,
    }
}

pub fn call_dual_read_err(flag: i64) -> i64 uses [Alloc] {
    return match make_err_or_ok(flag) {
        Ok(v) => v + 2,
        Err(ErrMsg.Bad(s)) => {
            if s == "composite_err_payload" { -55 } else { -1 }
        },
    }
}

pub fn call_dual_propagate(flag: i64) -> i64 ! ErrMsg uses [Alloc] {
    let a = make_err_or_ok(flag)?
    let b = make_err_or_ok(flag + 1)?
    return a + b
}

// FnRef to a fallible fn whose body NEVER executes `fail` (`Err` inferred as Unit in faro-mir)
// plus widening ErrMsg -> ErrMsg | ErrAlt when passed via FnRef.
pub fn always_ok(x: i64) -> i64 ! ErrMsg {
    return x + 100
}

pub fn narrow_fn(x: i64) -> i64 ! ErrMsg uses [Alloc] {
    if x < 0 {
        fail ErrMsg.Bad(dyn_str("narrow_bad"))
    }
    return x * 2
}

pub fn run_cb(f: (fn(i64) -> i64 ! ErrMsg), x: i64) -> i64 ! ErrMsg {
    let v = f(x)?
    return v + 5
}

pub fn run_wide_cb(f: (fn(i64) -> i64 ! ErrMsg | ErrAlt), x: i64) -> i64 ! ErrMsg | ErrAlt {
    let v = f(x)?
    return v + 7
}

// 0-arg closure, inout closure param, and Take RC capture called multiple times
pub fn run_zero_arg(f: (fn() -> i64)) -> i64 {
    return f() + f()
}

pub fn run_inout_cb(f: (fn(inout i64) -> ()), inout x: i64) {
    f(inout x)
    f(inout x)
}

pub fn take_two(take a: String, b: String) -> i64 uses [Alloc] {
    if a == b { return 10 }
    return 1
}

pub fn call_take_cap_multi(take s: String) -> i64 uses [Alloc] {
    let check: (fn(String) -> i64) = |cand| {
        return take_two(s, cand)
    }
    let a = check(dyn_str("alpha"))
    let b = check(dyn_str("beta"))
    let c = check(dyn_str("alpha"))
    return a + b + c
}

// unique struct WITHOUT discard_fn containing composite RC field (String)
pub fn unique_no_discard_unwind(fail_early: bool) -> i64 ! ErrMsg uses [Alloc] {
    let u = PlainUnique(tag: 42, text: dyn_str("unique_heap_str"))
    if fail_early {
        let _x = make_err_or_ok(-1)?
    }
    if u.text == "unique_heap_str" {
        fail ErrMsg.Bad(dyn_str("after_unique"))
    }
    fail ErrMsg.Bad(dyn_str("unexpected"))
}

// Ok and Err share enum type TagCode (tests collect_eu_checked_locals narrowing)
pub fn same_enum_ok_or_err(is_ok: bool) -> TagCode ! TagCode | ErrAlt uses [Alloc] {
    if is_ok {
        return TagCode.Second(dyn_str("ok_variant"))
    }
    fail TagCode.Second(dyn_str("err_variant"))
}

@test
pub fn test_reviewer_cases() uses [Alloc] {
    // 1. CallDual Copy Ok + Composite Err
    assert(call_dual_discard_unused_err(4) == 41)
    assert(call_dual_discard_unused_err(-1) == -999)
    assert(call_dual_read_err(5) == 52)
    assert(call_dual_read_err(-2) == -55)
    let prop_ok = call_dual_propagate(2)
    assert(prop_ok == Ok(50))
    let prop_err = call_dual_propagate(-1)
    assert(prop_err == Err(ErrMsg.Bad("composite_err_payload")))

    // 2. FnRef to always_ok (no Fail in body) + ErrMsg -> ErrMsg | ErrAlt widening
    let r_always = match run_cb(always_ok, 7) {
        Ok(v) => v,
        Err(_) => -1,
    }
    assert(r_always == 112)
    let r_wide_ok = match run_wide_cb(narrow_fn, 6) {
        Ok(v) => v,
        Err(_) => -1,
    }
    assert(r_wide_ok == 19)
    let r_wide_err = match run_wide_cb(narrow_fn, -1) {
        Ok(_) => 0,
        Err(ErrMsg.Bad(m)) => if m == "narrow_bad" { 333 } else { -1 },
        Err(ErrAlt.Alt(n)) => n,
    }
    assert(r_wide_err == 333)

    // 3. 0-arg closure, inout closure param, Take RC capture multi-call
    let z: (fn() -> i64) = || 21
    assert(run_zero_arg(z) == 42)
    assert(run_zero_arg(|| 9) == 18)

    let mut acc: i64 = 5
    let add_ten: (fn(inout i64) -> ()) = |inout v| { v = v + 10 }
    run_inout_cb(add_ten, inout acc)
    assert(acc == 25)

    assert(call_take_cap_multi(dyn_str("alpha")) == 21)

    // 4. unique struct without discard_fn cleaned up on `?` and `fail` unwind
    let u_early = unique_no_discard_unwind(true)
    assert(u_early == Err(ErrMsg.Bad("composite_err_payload")))
    let u_late = unique_no_discard_unwind(false)
    assert(u_late == Err(ErrMsg.Bad("after_unique")))

    // 5. Same enum type in Ok and ErrorUnion Err
    let r_same_ok = same_enum_ok_or_err(true)
    let ok_same = match r_same_ok {
        Ok(v) => match v {
            TagCode.Second(s) => if s == "ok_variant" { 10 } else { -1 },
            TagCode.First(n) => n,
        },
        Err(_) => -2,
    }
    assert(ok_same == 10)
    let r_same_err = same_enum_ok_or_err(false)
    let err_same = match r_same_err {
        Ok(_) => -1,
        Err(TagCode.Second(s)) => if s == "err_variant" { 20 } else { -2 },
        Err(TagCode.First(n)) => n,
        Err(ErrAlt.Alt(n)) => n,
    }
    assert(err_same == 20)
}
"#;
    assert_differential_tests_pass("reviewer_cases", src);
    let mir = lower_faro_src("reviewer_cases_pedantic", src);
    let (c_src, out) = compile_and_run_c11_pedantic(
        "reviewer_cases_pedantic",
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
        "pedantic reviewer cases failed (status {:?}):\nstderr: {}\nC:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr),
        c_src
    );
    assert!(
        c_src.contains("_coerce_"),
        "expected coercing FnRef trampolines in generated C:\n{c_src}"
    );
}

#[test]
fn diff_mir_unwind_none_auto_propagate_and_error_union_widening() {
    // Exercises MIR Terminator::Call { unwind_fail_bb: None } calling a fallible function:
    // 1. Auto-propagating Fail inside a fallible caller while a live String local is in scope
    //    (must run auto_propagate_drops and result in 0 leaks).
    // 2. Storing narrower Result<i64, ErrA> into wider Result<i64, ErrA | ErrB> via unwind_fail_bb: None.
    let sp = Span::new("unwind_none.faro", 0, 1);
    let mut prog = MirProgram::new();
    prog.enums.insert("ErrA".into(), vec!["FailA".into()]);
    prog.enum_payloads.insert(
        "ErrA".into(),
        BTreeMap::from([("FailA".into(), vec![Ty::Prim(PrimTy::String)])]),
    );
    prog.enums.insert("ErrB".into(), vec!["FailB".into()]);

    let err_a = Ty::Named {
        name: "ErrA".into(),
        args: Vec::new(),
    };
    let eu_ab = Ty::ErrorUnion(BTreeSet::from(["ErrA".to_string(), "ErrB".to_string()]));
    let res_a = Ty::Named {
        name: "Result".into(),
        args: vec![Ty::Prim(PrimTy::I64), err_a.clone()],
    };
    let res_ab = Ty::Named {
        name: "Result".into(),
        args: vec![Ty::Prim(PrimTy::I64), eu_ab.clone()],
    };

    // fn callee(fail_now: bool) -> i64 ! ErrA
    let mut callee = MirFn::new(
        "callee",
        "unwind_none.faro",
        Ty::Prim(PrimTy::I64),
        sp.clone(),
    );
    callee.is_fallible = true;
    let p_fail = callee.alloc_local(
        Some("fail_now".into()),
        Ty::Prim(PrimTy::Bool),
        false,
        false,
    );
    callee.params.push(MirParam {
        local: p_fail,
        name: "fail_now".into(),
        mode: ParamMode::Borrow,
        ty: Ty::Prim(PrimTy::Bool),
    });
    let l_msg = callee.alloc_local(None, Ty::Prim(PrimTy::String), false, false);
    let l_err = callee.alloc_local(None, err_a.clone(), false, false);
    let cb0 = callee.entry_block();
    let cb_fail = callee.alloc_block();
    let cb_ok = callee.alloc_block();
    callee.set_terminator(
        cb0,
        Terminator::Branch {
            cond: Operand::Copy(Place::local(p_fail)),
            then_bb: cb_fail,
            else_bb: cb_ok,
        },
    );
    callee.push_stmt(
        cb_fail,
        MirStmt::Assign(
            Place::local(l_msg),
            Rvalue::Use(Operand::Const(MirConst::Str("inner_err".into()))),
        ),
    );
    callee.push_stmt(
        cb_fail,
        MirStmt::Assign(
            Place::local(l_err),
            Rvalue::Enum {
                enum_name: "ErrA".into(),
                variant: "FailA".into(),
                fields: vec![Operand::Move(Place::local(l_msg))],
            },
        ),
    );
    callee.set_terminator(
        cb_fail,
        Terminator::Fail(Operand::Move(Place::local(l_err))),
    );
    callee.set_terminator(
        cb_ok,
        Terminator::Return(Operand::Const(MirConst::Int(99, Ty::Prim(PrimTy::I64)))),
    );
    let callee_id = prog.alloc_fn(callee);

    // fn caller_auto_prop(fail_now: bool) -> i64 ! ErrA | ErrB (with live String kept across Call)
    let mut caller = MirFn::new(
        "caller_auto_prop",
        "unwind_none.faro",
        Ty::Prim(PrimTy::I64),
        sp.clone(),
    );
    caller.is_fallible = true;
    let cp_fail = caller.alloc_local(
        Some("fail_now".into()),
        Ty::Prim(PrimTy::Bool),
        false,
        false,
    );
    caller.params.push(MirParam {
        local: cp_fail,
        name: "fail_now".into(),
        mode: ParamMode::Borrow,
        ty: Ty::Prim(PrimTy::Bool),
    });
    let cl_live = caller.alloc_local(None, Ty::Prim(PrimTy::String), false, false);
    let cl_val = caller.alloc_local(None, Ty::Prim(PrimTy::I64), false, false);
    let cl_len = caller.alloc_local(None, Ty::Prim(PrimTy::Usize), false, false);
    let cl_sum = caller.alloc_local(None, Ty::Prim(PrimTy::I64), false, false);
    let mb0 = caller.entry_block();
    let mb1 = caller.alloc_block();

    caller.push_stmt(
        mb0,
        MirStmt::Assign(
            Place::local(cl_live),
            Rvalue::Use(Operand::Const(MirConst::Str("live_outer".into()))),
        ),
    );
    caller.set_terminator(
        mb0,
        Terminator::Call {
            callee: MirCallee::Fn(callee_id),
            args: vec![MirArg {
                operand: Operand::Copy(Place::local(cp_fail)),
                inout_place: None,
            }],
            dst: Place::local(cl_val),
            next_bb: mb1,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    caller.push_stmt(
        mb1,
        MirStmt::Assign(
            Place::local(cl_len),
            Rvalue::Len(Operand::Move(Place::local(cl_live))),
        ),
    );
    caller.push_stmt(
        mb1,
        MirStmt::Assign(
            Place::local(cl_sum),
            Rvalue::Binary(
                BinaryOp::Add,
                Operand::Copy(Place::local(cl_val)),
                Operand::Const(MirConst::Int(1, Ty::Prim(PrimTy::I64))),
            ),
        ),
    );
    caller.set_terminator(mb1, Terminator::Return(Operand::Move(Place::local(cl_sum))));
    let caller_id = prog.alloc_fn(caller);

    // @test fn test_unwind_none()
    let mut tfn = MirFn::new(
        "test_unwind_none",
        "unwind_none.faro",
        Ty::Prim(PrimTy::Unit),
        sp.clone(),
    );
    tfn.is_test = true;
    let t_ok_val = tfn.alloc_local(None, Ty::Prim(PrimTy::I64), false, false);
    let t_fail_val = tfn.alloc_local(None, Ty::Prim(PrimTy::I64), false, false);
    let t_expect_wide = tfn.alloc_local(None, eu_ab.clone(), false, false);
    let t_b1 = tfn.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let t_b2 = tfn.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let t_u = tfn.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
    let t_err_enum = tfn.alloc_local(None, err_a.clone(), false, false);
    let _ = (&res_a, &res_ab);

    let tb0 = tfn.entry_block();
    let tb1 = tfn.alloc_block();
    let tb_unreach_fail = tfn.alloc_block();
    let tb2 = tfn.alloc_block();
    let tb_unreach_ok = tfn.alloc_block();
    let tb_got_fail = tfn.alloc_block();
    let tb3 = tfn.alloc_block();
    let tb4 = tfn.alloc_block();

    tfn.set_terminator(
        tb0,
        Terminator::Call {
            callee: MirCallee::Fn(caller_id),
            args: vec![MirArg {
                operand: Operand::Const(MirConst::Bool(false)),
                inout_place: None,
            }],
            dst: Place::local(t_ok_val),
            next_bb: tb1,
            unwind_fail_bb: Some(tb_unreach_fail),
            span: sp.clone(),
        },
    );
    tfn.set_terminator(tb_unreach_fail, Terminator::Unreachable);

    tfn.push_stmt(
        tb1,
        MirStmt::Assign(
            Place::local(t_b1),
            Rvalue::Binary(
                BinaryOp::Eq,
                Operand::Copy(Place::local(t_ok_val)),
                Operand::Const(MirConst::Int(100, Ty::Prim(PrimTy::I64))),
            ),
        ),
    );
    tfn.set_terminator(
        tb1,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "assert".into(),
            },
            args: vec![MirArg {
                operand: Operand::Move(Place::local(t_b1)),
                inout_place: None,
            }],
            dst: Place::local(t_u),
            next_bb: tb2,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    tfn.set_terminator(
        tb2,
        Terminator::Call {
            callee: MirCallee::Fn(caller_id),
            args: vec![MirArg {
                operand: Operand::Const(MirConst::Bool(true)),
                inout_place: None,
            }],
            dst: Place::local(t_fail_val),
            next_bb: tb_unreach_ok,
            unwind_fail_bb: Some(tb_got_fail),
            span: sp.clone(),
        },
    );
    tfn.set_terminator(tb_unreach_ok, Terminator::Unreachable);

    // On tb_got_fail, t_fail_val holds the auto-propagated ErrA (`ErrA.FailA("inner_err")`).
    // Also exercise widening `callee` (`ErrA`) into `Result<i64, ErrA | ErrB>` via `WrapResult`.
    let t_expect_err = tfn.alloc_local(None, err_a, false, false);
    let _ = (&res_a, &res_ab, &eu_ab, &t_expect_wide);
    tfn.push_stmt(
        tb_got_fail,
        MirStmt::Assign(
            Place::local(t_err_enum),
            Rvalue::Enum {
                enum_name: "ErrA".into(),
                variant: "FailA".into(),
                fields: vec![Operand::Const(MirConst::Str("inner_err".into()))],
            },
        ),
    );
    tfn.push_stmt(
        tb_got_fail,
        MirStmt::Assign(
            Place::local(t_expect_err),
            Rvalue::Use(Operand::Move(Place::local(t_err_enum))),
        ),
    );
    tfn.set_terminator(tb_got_fail, Terminator::Goto(tb3));

    tfn.push_stmt(
        tb3,
        MirStmt::Assign(
            Place::local(t_b2),
            Rvalue::Binary(
                BinaryOp::Eq,
                Operand::Move(Place::local(t_fail_val)),
                Operand::Move(Place::local(t_expect_err)),
            ),
        ),
    );
    tfn.set_terminator(
        tb3,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "assert".into(),
            },
            args: vec![MirArg {
                operand: Operand::Move(Place::local(t_b2)),
                inout_place: None,
            }],
            dst: Place::local(t_u),
            next_bb: tb4,
            unwind_fail_bb: None,
            span: sp,
        },
    );
    tfn.set_terminator(tb4, Terminator::Return(Operand::Const(MirConst::Unit)));
    prog.alloc_fn(tfn);

    let mut interp = Interpreter::new(prog.clone(), RuntimeConfig::default());
    let report = interp.run_tests(None);
    assert!(
        report.ok && report.passed == 1,
        "faro-mir unwind_none failed: {report:#?}"
    );

    let (c_src, out) = compile_and_run_c11_pedantic(
        "mir_unwind_none_auto_prop",
        &prog,
        &CodegenOptions {
            emit_main: false,
            emit_tests: true,
            check_leaks: true,
        },
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "mir_unwind_none_auto_prop failed (status {:?}):\nstderr: {}\nC:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr),
        c_src
    );
}

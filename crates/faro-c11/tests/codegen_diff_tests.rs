use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use faro_c11::{compile_c11_exe, emit_c11, write_runtime_files, CcConfig, CodegenOptions};
use faro_check::{check_workspace_detailed, SourceFile};
use faro_diag::Span;
use faro_mir::{
    lower_workspace, BlockId, ContractMode, Interpreter, MatchTestKind, MirArg, MirCallee,
    MirConst, MirFn, MirParam, MirProgram, MirStaticDef, MirStmt, Operand, Place, Projection,
    RuntimeConfig, Rvalue, Terminator,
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
            contract_mode: ContractMode::All,
            test_filter: None,
            freestanding: false,
            ..Default::default()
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
            contract_mode: ContractMode::All,
            test_filter: None,
            freestanding: false,
            ..Default::default()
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
            contract_mode: ContractMode::All,
            test_filter: None,
            freestanding: false,
            ..Default::default()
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

    // Unbound capability ops compile cleanly and emit an `unbound_cap` runtime trap matching faro-mir.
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
    let mut cap_interp = Interpreter::new(cap_mir.clone(), RuntimeConfig::default());
    let cap_trap = cap_interp
        .call_fn_by_name("log_it", vec![])
        .expect_err("expected faro-mir UnboundCapability trap");
    assert_eq!(cap_trap.kind, faro_mir::TrapKind::UnboundCapability);
    let emitted_cap = emit_c11(&cap_mir, &CodegenOptions::default())
        .expect("emit_c11 should succeed for unbound capability op");
    assert!(
        emitted_cap.c_source.contains("faro_trap(\"unbound_cap\""),
        "expected unbound_cap runtime trap in C source:\n{}",
        emitted_cap.c_source
    );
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
            contract_mode: ContractMode::All,
            test_filter: None,
            freestanding: false,
            ..Default::default()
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
            contract_mode: ContractMode::All,
            test_filter: None,
            freestanding: false,
            ..Default::default()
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
            contract_mode: ContractMode::All,
            test_filter: None,
            freestanding: false,
            ..Default::default()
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
            contract_mode: ContractMode::All,
            test_filter: None,
            freestanding: false,
            ..Default::default()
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
            contract_mode: ContractMode::All,
            test_filter: None,
            freestanding: false,
            ..Default::default()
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
            contract_mode: ContractMode::All,
            test_filter: None,
            freestanding: false,
            ..Default::default()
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
            contract_mode: ContractMode::All,
            test_filter: None,
            freestanding: false,
            ..Default::default()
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
            contract_mode: ContractMode::All,
            test_filter: None,
            freestanding: false,
            ..Default::default()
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

#[test]
fn diff_builtins_forall_exists_strings_and_slices() {
    // 1. Faro source program exercising str, String, Slice, MutSlice, size_of/align_of, and primitive methods.
    let src = r#"
@repr(C)
pub struct Regs {
    pub ctrl: u32,
    pub status: u16,
    pub flags: u16,
}

pub struct I64Box {
    pub val: i64,
}

fn check_slice_sum(xs: Slice<i64>) -> i64 {
    let mut sum: i64 = 0
    let mut i: usize = 0
    while i < xs.len() {
        sum = sum + xs[i]
        i = i + 1
    }
    return sum
}

fn sum_box_slice(xs: Slice<I64Box>) -> i64 {
    let mut sum: i64 = 0
    let mut i: usize = 0
    while i < xs.len() {
        let r: Ref<I64Box> = xs.at(i)
        sum = sum + r.val
        i = i + 1
    }
    return sum
}

@test
pub fn test_strings_and_slices() uses [Alloc] {
    let s0: String = String.new()
    assert(s0.is_empty())
    assert(s0.len() == 0)

    let raw: str = "  hello, faro!  "
    let trimmed: str = raw.trim()
    assert(trimmed == "hello, faro!")
    assert(trimmed.len() == 12)
    assert(!trimmed.is_empty())
    assert(trimmed.byte_at(0) == 0x68)
    assert(trimmed.starts_with("hello"))
    assert(trimmed.ends_with("faro!"))
    assert(!trimmed.starts_with("world"))
    assert(!trimmed.ends_with("hello"))
    assert(trimmed.eq("hello, faro!"))

    let sub: str = trimmed.slice(7, 11)
    assert(sub == "faro")
    let sub_empty: str = trimmed.slice(3, 3)
    assert(sub_empty.is_empty())

    let bytes: Slice<u8> = sub.bytes()
    assert(bytes.len() == 4)
    assert(!bytes.is_empty())
    assert(bytes[0] == 0x66)
    assert(bytes[3] == 0x6f)
    let sub_bytes: Slice<u8> = bytes.slice(1, 3)
    assert(sub_bytes.len() == 2)
    assert(sub_bytes[0] == 0x61)
    assert(sub_bytes[1] == 0x72)

    let empty_sl: Slice<i64> = Slice.empty()
    assert(empty_sl.is_empty())
    assert(empty_sl.len() == 0)

    assert("42".parse_u64() == Some(42))
    assert("+007".parse_u64() == Some(7))
    assert("bad".parse_u64() == None)
    assert("-123".parse_i64() == Some(-123))
    assert("99999999999999999999999".parse_i64() == None)

    let owned_s: String = sub.to_string()
    let view_s: str = owned_s.as_str()
    assert(view_s == "faro")

    let joined: String = String.concat(["a", "-", sub, "!"])
    assert(joined == "a-faro!")

    let n_i: i64 = -42
    let n_u: u64 = 18446744073709551615
    let b_t: bool = true
    let ch: char = 'Z'
    let f_v: f64 = 1.5
    let formatted: String = String.fmt(
        "i={} u={} b={} c={} f={}",
        [n_i.to_string(), n_u.to_string(), b_t.to_string(), ch.to_string(), f_v.to_string()]
    )
    assert(formatted == "i=-42 u=18446744073709551615 b=true c=Z f=1.5")

    // Slice<i64> from array literal & MutSlice ops via Vec
    assert(check_slice_sum([10, 20, 30]) == 60)

    let mut vb: Vec<I64Box> = Vec.new()
    vb.push(I64Box(val: 1))
    vb.push(I64Box(val: 2))
    vb.push(I64Box(val: 3))
    let mut ms: MutSlice<I64Box> = vb.as_mut_slice()
    assert(ms.len() == 3)
    assert(!ms.is_empty())
    ms.at_mut(1).val = 20
    ms.swap(0, 2)
    assert(ms.at(0).val == 3)
    assert(ms.at(1).val == 20)
    assert(ms.at(2).val == 1)
    let sl_ro: Slice<I64Box> = ms.as_slice()
    assert(sum_box_slice(sl_ro) == 24)
}

@test
pub fn test_prim_methods_and_layout() uses [Alloc] {
    // Integer conversions
    let x32: u32 = 0x12345678
    let low8: u8 = u8.from_u32(x32)
    assert(low8 == 0x78)
    let neg_i8: i8 = i8.from_i64(-5)
    assert(neg_i8 == -5)
    let wide_i64: i64 = i64.from_i8(neg_i8)
    assert(wide_i64 == -5)

    // Wrapping, saturating, checked
    let max8: u8 = 250
    assert(max8.wrapping_add(10) == 4)
    let zero8: u8 = 0
    assert(zero8.wrapping_sub(1) == 255)
    let mul16: u16 = 300
    assert(mul16.wrapping_mul(300) == 24464)

    assert(max8.saturating_add(20) == 255)
    assert(zero8.saturating_sub(5) == 0)
    let smin: i8 = -120
    let i8_min: i8 = -127 - 1
    assert(smin.saturating_sub(20) == i8_min)
    assert(smin.saturating_mul(-2) == 127)

    assert(max8.checked_add(5) == Some(255))
    assert(max8.checked_add(6) == None)
    assert(zero8.checked_sub(1) == None)
    assert(smin.checked_mul(2) == None)
    let ok_mul: i8 = 10
    assert(ok_mul.checked_mul(-12) == Some(-120))

    assert(size_of(Regs) == 8)
    assert(align_of(Regs) == 4)
    assert(size_of(u32) == 4)
    assert(align_of(u64) == 8)
}
"#;
    assert_differential_tests_pass("builtins_str_slice_prim_faro", src);
    let mir = lower_faro_src("builtins_str_slice_prim_pedantic", src);
    let (c_src, out) = compile_and_run_c11_pedantic(
        "builtins_str_slice_prim_pedantic",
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
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "pedantic builtins_str_slice_prim failed (status {:?}):\nstderr: {}\nC:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr),
        c_src
    );

    // 2. Direct MIR program testing forall, exists, str.contains, str.as_bytes,
    //    Slice.get, Slice.split_at, Vec.get, Vec.set, Shared.copy, and prim min/max/abs.
    let sp = Span::new("mir_builtins.faro", 0, 1);
    let mut prog = MirProgram::new();

    // Predicate: fn is_even(x: i64) -> bool
    let mut pred_even = MirFn::new(
        "is_even",
        "mir_builtins.faro",
        Ty::Prim(PrimTy::Bool),
        sp.clone(),
    );
    let px = pred_even.alloc_local(Some("x".into()), Ty::Prim(PrimTy::I64), false, false);
    pred_even.params.push(MirParam {
        local: px,
        name: "x".into(),
        mode: ParamMode::Borrow,
        ty: Ty::Prim(PrimTy::I64),
    });
    let p_rem = pred_even.alloc_local(None, Ty::Prim(PrimTy::I64), false, false);
    let p_res = pred_even.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let pb0 = pred_even.entry_block();
    pred_even.push_stmt(
        pb0,
        MirStmt::Assign(
            Place::local(p_rem),
            Rvalue::Binary(
                BinaryOp::Rem,
                Operand::Copy(Place::local(px)),
                Operand::Const(MirConst::Int(2, Ty::Prim(PrimTy::I64))),
            ),
        ),
    );
    pred_even.push_stmt(
        pb0,
        MirStmt::Assign(
            Place::local(p_res),
            Rvalue::Binary(
                BinaryOp::Eq,
                Operand::Move(Place::local(p_rem)),
                Operand::Const(MirConst::Int(0, Ty::Prim(PrimTy::I64))),
            ),
        ),
    );
    pred_even.set_terminator(pb0, Terminator::Return(Operand::Move(Place::local(p_res))));
    let pred_even_id = prog.alloc_fn(pred_even);

    // Predicate: fn lt_target(target: i64, x: i64) -> bool (captures `target`)
    let mut pred_lt = MirFn::new(
        "lt_target",
        "mir_builtins.faro",
        Ty::Prim(PrimTy::Bool),
        sp.clone(),
    );
    let cap_t = pred_lt.alloc_local(Some("target".into()), Ty::Prim(PrimTy::I64), false, false);
    let arg_i = pred_lt.alloc_local(Some("i".into()), Ty::Prim(PrimTy::I64), false, false);
    pred_lt.params.push(MirParam {
        local: cap_t,
        name: "target".into(),
        mode: ParamMode::Borrow,
        ty: Ty::Prim(PrimTy::I64),
    });
    pred_lt.params.push(MirParam {
        local: arg_i,
        name: "i".into(),
        mode: ParamMode::Borrow,
        ty: Ty::Prim(PrimTy::I64),
    });
    let lt_res = pred_lt.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let ltb0 = pred_lt.entry_block();
    pred_lt.push_stmt(
        ltb0,
        MirStmt::Assign(
            Place::local(lt_res),
            Rvalue::Binary(
                BinaryOp::Lt,
                Operand::Copy(Place::local(arg_i)),
                Operand::Copy(Place::local(cap_t)),
            ),
        ),
    );
    pred_lt.set_terminator(
        ltb0,
        Terminator::Return(Operand::Move(Place::local(lt_res))),
    );
    let pred_lt_id = prog.alloc_fn(pred_lt);

    // @test fn test_mir_builtins()
    let fn_lt_ty = Ty::Fn {
        params: vec![(ParamMode::Borrow, Ty::Prim(PrimTy::I64))],
        ret: Box::new(faro_types::ty::RetTy::pure(Ty::Prim(PrimTy::Bool))),
        uses: Vec::new(),
    };
    let vec_str_ty = Ty::Named {
        name: "Vec".into(),
        args: vec![Ty::Prim(PrimTy::String)],
    };
    let opt_str_ty = Ty::Named {
        name: "Option".into(),
        args: vec![Ty::Prim(PrimTy::String)],
    };
    let slice_str_ty = Ty::Named {
        name: "Slice".into(),
        args: vec![Ty::Prim(PrimTy::String)],
    };
    let slice_pair_ty = Ty::Tuple(vec![slice_str_ty.clone(), slice_str_ty.clone()]);
    let slice_u8_ty = Ty::Named {
        name: "Slice".into(),
        args: vec![Ty::Prim(PrimTy::U8)],
    };
    let shared_str_ty = Ty::Named {
        name: "Shared".into(),
        args: vec![Ty::Prim(PrimTy::String)],
    };

    let mut quant_prog = prog.clone();
    let mut qf = MirFn::new(
        "test_quant_diff",
        "mir_builtins.faro",
        Ty::Prim(PrimTy::Unit),
        sp.clone(),
    );
    qf.is_test = true;
    let q_rng = qf.alloc_local(
        None,
        Ty::Range(Box::new(Ty::Prim(PrimTy::I64))),
        false,
        false,
    );
    let q_cl = qf.alloc_local(None, fn_lt_ty.clone(), false, false);
    let q_b1 = qf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let q_b2 = qf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let q_b3 = qf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let q_b4 = qf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let q_u = qf.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
    let qb0 = qf.entry_block();
    let qb1 = qf.alloc_block();
    let qb2 = qf.alloc_block();
    let qb3 = qf.alloc_block();
    let qb4 = qf.alloc_block();
    let qb5 = qf.alloc_block();
    let qb6 = qf.alloc_block();
    qf.push_stmt(
        qb0,
        MirStmt::Assign(
            Place::local(q_rng),
            Rvalue::Binary(
                BinaryOp::Range,
                Operand::Const(MirConst::Int(0, Ty::Prim(PrimTy::I64))),
                Operand::Const(MirConst::Int(5, Ty::Prim(PrimTy::I64))),
            ),
        ),
    );
    qf.push_stmt(
        qb0,
        MirStmt::Assign(
            Place::local(q_cl),
            Rvalue::Closure {
                fn_id: pred_lt_id,
                captures: vec![(
                    "target".into(),
                    Operand::Const(MirConst::Int(10, Ty::Prim(PrimTy::I64))),
                )],
            },
        ),
    );
    qf.set_terminator(
        qb0,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "forall".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Copy(Place::local(q_rng)),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Move(Place::local(q_cl)),
                    inout_place: None,
                },
            ],
            dst: Place::local(q_b1),
            next_bb: qb1,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    qf.set_terminator(
        qb1,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "assert".into(),
            },
            args: vec![MirArg {
                operand: Operand::Move(Place::local(q_b1)),
                inout_place: None,
            }],
            dst: Place::local(q_u),
            next_bb: qb2,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    qf.set_terminator(
        qb2,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "forall".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Copy(Place::local(q_rng)),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Const(MirConst::FnRef(pred_even_id)),
                    inout_place: None,
                },
            ],
            dst: Place::local(q_b2),
            next_bb: qb3,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    qf.push_stmt(
        qb3,
        MirStmt::Assign(
            Place::local(q_b3),
            Rvalue::Unary(far_not(), Operand::Move(Place::local(q_b2))),
        ),
    );
    qf.set_terminator(
        qb3,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "assert".into(),
            },
            args: vec![MirArg {
                operand: Operand::Move(Place::local(q_b3)),
                inout_place: None,
            }],
            dst: Place::local(q_u),
            next_bb: qb4,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    qf.set_terminator(
        qb4,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "exists".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Move(Place::local(q_rng)),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Const(MirConst::FnRef(pred_even_id)),
                    inout_place: None,
                },
            ],
            dst: Place::local(q_b4),
            next_bb: qb5,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    qf.set_terminator(
        qb5,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "assert".into(),
            },
            args: vec![MirArg {
                operand: Operand::Move(Place::local(q_b4)),
                inout_place: None,
            }],
            dst: Place::local(q_u),
            next_bb: qb6,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    qf.set_terminator(qb6, Terminator::Return(Operand::Const(MirConst::Unit)));
    quant_prog.alloc_fn(qf);

    let mut q_interp = Interpreter::new(quant_prog.clone(), RuntimeConfig::default());
    let q_report = q_interp.run_tests(None);
    assert!(
        q_report.ok && q_report.passed == 1,
        "faro-mir quant_prog failed: {q_report:#?}"
    );
    let (qc, qout) = compile_and_run_c11_pedantic(
        "mir_quant_diff",
        &quant_prog,
        &CodegenOptions {
            emit_main: false,
            emit_tests: true,
            check_leaks: true,
            contract_mode: ContractMode::All,
            test_filter: None,
            freestanding: false,
            ..Default::default()
        },
    );
    assert_eq!(
        qout.status.code(),
        Some(0),
        "mir_quant_diff failed (status {:?}):\nstderr: {}\nC:\n{}",
        qout.status.code(),
        String::from_utf8_lossy(&qout.stderr),
        qc
    );

    let mut tf = MirFn::new(
        "test_mir_builtins",
        "mir_builtins.faro",
        Ty::Prim(PrimTy::Unit),
        sp.clone(),
    );
    tf.is_test = true;
    let l_rng = tf.alloc_local(
        None,
        Ty::Range(Box::new(Ty::Prim(PrimTy::I64))),
        false,
        false,
    );
    let l_cl = tf.alloc_local(None, fn_lt_ty, false, false);
    let l_b1 = tf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let l_b2 = tf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let l_b3 = tf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let l_b4 = tf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let l_u = tf.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
    let l_hay = tf.alloc_local(None, Ty::Prim(PrimTy::String), false, false);
    let l_bytes = tf.alloc_local(None, slice_u8_ty, false, false);
    let l_blen = tf.alloc_local(None, Ty::Prim(PrimTy::Usize), false, false);
    let l_b5 = tf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let l_vec = tf.alloc_local(None, vec_str_ty, false, false);
    let l_s0 = tf.alloc_local(None, Ty::Prim(PrimTy::String), false, false);
    let l_s1 = tf.alloc_local(None, Ty::Prim(PrimTy::String), false, false);
    let l_s2 = tf.alloc_local(None, Ty::Prim(PrimTy::String), false, false);
    let l_opt0 = tf.alloc_local(None, opt_str_ty.clone(), false, false);
    let l_opt1 = tf.alloc_local(None, opt_str_ty.clone(), false, false);
    let l_opt_exp = tf.alloc_local(None, opt_str_ty.clone(), false, false);
    let l_b6 = tf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let l_b7 = tf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let l_sl = tf.alloc_local(None, slice_str_ty, false, false);
    let l_split = tf.alloc_local(None, slice_pair_ty, false, false);
    let l_sl_opt = tf.alloc_local(None, opt_str_ty, false, false);
    let l_b8 = tf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let l_sh1 = tf.alloc_local(None, shared_str_ty.clone(), false, false);
    let l_sh2 = tf.alloc_local(None, shared_str_ty, false, false);
    let l_b9 = tf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let l_min = tf.alloc_local(None, Ty::Prim(PrimTy::I64), false, false);
    let l_max = tf.alloc_local(None, Ty::Prim(PrimTy::I64), false, false);
    let l_abs = tf.alloc_local(None, Ty::Prim(PrimTy::I64), false, false);
    let l_b10 = tf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);

    let mut bbs = Vec::new();
    for _ in 0..24 {
        bbs.push(tf.alloc_block());
    }
    let mut cur = 0usize;
    let b0 = tf.entry_block();

    // bb0: range 0..5, closure lt(10), forall(0..5, lt(10)) -> true
    tf.push_stmt(
        b0,
        MirStmt::Assign(
            Place::local(l_rng),
            Rvalue::Binary(
                BinaryOp::Range,
                Operand::Const(MirConst::Int(0, Ty::Prim(PrimTy::I64))),
                Operand::Const(MirConst::Int(5, Ty::Prim(PrimTy::I64))),
            ),
        ),
    );
    tf.push_stmt(
        b0,
        MirStmt::Assign(
            Place::local(l_cl),
            Rvalue::Closure {
                fn_id: pred_lt_id,
                captures: vec![(
                    "target".into(),
                    Operand::Const(MirConst::Int(10, Ty::Prim(PrimTy::I64))),
                )],
            },
        ),
    );
    tf.set_terminator(
        b0,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "forall".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Copy(Place::local(l_rng)),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Move(Place::local(l_cl)),
                    inout_place: None,
                },
            ],
            dst: Place::local(l_b1),
            next_bb: bbs[cur],
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    // assert(l_b1)
    let cbb = bbs[cur];
    cur += 1;
    tf.set_terminator(
        cbb,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "assert".into(),
            },
            args: vec![MirArg {
                operand: Operand::Move(Place::local(l_b1)),
                inout_place: None,
            }],
            dst: Place::local(l_u),
            next_bb: bbs[cur],
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    // forall(0..5, is_even) -> false
    let cbb = bbs[cur];
    cur += 1;
    tf.set_terminator(
        cbb,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "forall".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Copy(Place::local(l_rng)),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Const(MirConst::FnRef(pred_even_id)),
                    inout_place: None,
                },
            ],
            dst: Place::local(l_b2),
            next_bb: bbs[cur],
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    // exists(0..5, is_even) -> true
    let cbb = bbs[cur];
    cur += 1;
    tf.push_stmt(
        cbb,
        MirStmt::Assign(
            Place::local(l_b3),
            Rvalue::Unary(far_not(), Operand::Move(Place::local(l_b2))),
        ),
    );
    tf.set_terminator(
        cbb,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "assert".into(),
            },
            args: vec![MirArg {
                operand: Operand::Move(Place::local(l_b3)),
                inout_place: None,
            }],
            dst: Place::local(l_u),
            next_bb: bbs[cur],
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    let cbb = bbs[cur];
    cur += 1;
    tf.set_terminator(
        cbb,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "exists".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Move(Place::local(l_rng)),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Const(MirConst::FnRef(pred_even_id)),
                    inout_place: None,
                },
            ],
            dst: Place::local(l_b4),
            next_bb: bbs[cur],
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    let cbb = bbs[cur];
    cur += 1;
    tf.set_terminator(
        cbb,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "assert".into(),
            },
            args: vec![MirArg {
                operand: Operand::Move(Place::local(l_b4)),
                inout_place: None,
            }],
            dst: Place::local(l_u),
            next_bb: bbs[cur],
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    // str.contains & str.as_bytes
    let cbb = bbs[cur];
    cur += 1;
    tf.push_stmt(
        cbb,
        MirStmt::Assign(
            Place::local(l_hay),
            Rvalue::Use(Operand::Const(MirConst::Str("hello-faro".into()))),
        ),
    );
    tf.set_terminator(
        cbb,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "str".into(),
                method: "contains".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Copy(Place::local(l_hay)),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Const(MirConst::Str("faro".into())),
                    inout_place: None,
                },
            ],
            dst: Place::local(l_b5),
            next_bb: bbs[cur],
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    let cbb = bbs[cur];
    cur += 1;
    tf.set_terminator(
        cbb,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "str".into(),
                method: "as_bytes".into(),
            },
            args: vec![MirArg {
                operand: Operand::Move(Place::local(l_hay)),
                inout_place: None,
            }],
            dst: Place::local(l_bytes),
            next_bb: bbs[cur],
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    let cbb = bbs[cur];
    cur += 1;
    tf.push_stmt(
        cbb,
        MirStmt::Assign(
            Place::local(l_blen),
            Rvalue::Len(Operand::Move(Place::local(l_bytes))),
        ),
    );
    tf.push_stmt(
        cbb,
        MirStmt::Assign(
            Place::local(l_b6),
            Rvalue::Binary(
                BinaryOp::Eq,
                Operand::Move(Place::local(l_blen)),
                Operand::Const(MirConst::Int(10, Ty::Prim(PrimTy::Usize))),
            ),
        ),
    );
    tf.push_stmt(
        cbb,
        MirStmt::Assign(
            Place::local(l_b5),
            Rvalue::Binary(
                BinaryOp::And,
                Operand::Copy(Place::local(l_b5)),
                Operand::Move(Place::local(l_b6)),
            ),
        ),
    );
    tf.set_terminator(
        cbb,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "assert".into(),
            },
            args: vec![MirArg {
                operand: Operand::Move(Place::local(l_b5)),
                inout_place: None,
            }],
            dst: Place::local(l_u),
            next_bb: bbs[cur],
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    // Vec<String>: new, push("one"), push("two"), set(0, "ZERO"), get(0), get(99), as_slice -> split_at -> Slice.get
    let cbb = bbs[cur];
    cur += 1;
    tf.set_terminator(
        cbb,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "Vec".into(),
                method: "new".into(),
            },
            args: Vec::new(),
            dst: Place::local(l_vec),
            next_bb: bbs[cur],
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    let cbb = bbs[cur];
    cur += 1;
    tf.push_stmt(
        cbb,
        MirStmt::Assign(
            Place::local(l_s0),
            Rvalue::Use(Operand::Const(MirConst::Str("one".into()))),
        ),
    );
    tf.set_terminator(
        cbb,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "Vec".into(),
                method: "push".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Copy(Place::local(l_vec)),
                    inout_place: Some(Place::local(l_vec)),
                },
                MirArg {
                    operand: Operand::Move(Place::local(l_s0)),
                    inout_place: None,
                },
            ],
            dst: Place::local(l_u),
            next_bb: bbs[cur],
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    let cbb = bbs[cur];
    cur += 1;
    tf.push_stmt(
        cbb,
        MirStmt::Assign(
            Place::local(l_s1),
            Rvalue::Use(Operand::Const(MirConst::Str("two".into()))),
        ),
    );
    tf.set_terminator(
        cbb,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "Vec".into(),
                method: "push".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Copy(Place::local(l_vec)),
                    inout_place: Some(Place::local(l_vec)),
                },
                MirArg {
                    operand: Operand::Move(Place::local(l_s1)),
                    inout_place: None,
                },
            ],
            dst: Place::local(l_u),
            next_bb: bbs[cur],
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    let cbb = bbs[cur];
    cur += 1;
    tf.push_stmt(
        cbb,
        MirStmt::Assign(
            Place::local(l_s2),
            Rvalue::Use(Operand::Const(MirConst::Str("ZERO".into()))),
        ),
    );
    tf.set_terminator(
        cbb,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "Vec".into(),
                method: "set".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Copy(Place::local(l_vec)),
                    inout_place: Some(Place::local(l_vec)),
                },
                MirArg {
                    operand: Operand::Const(MirConst::Int(0, Ty::Prim(PrimTy::Usize))),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Move(Place::local(l_s2)),
                    inout_place: None,
                },
            ],
            dst: Place::local(l_u),
            next_bb: bbs[cur],
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    let cbb = bbs[cur];
    cur += 1;
    tf.set_terminator(
        cbb,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "Vec".into(),
                method: "get".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Copy(Place::local(l_vec)),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Const(MirConst::Int(0, Ty::Prim(PrimTy::Usize))),
                    inout_place: None,
                },
            ],
            dst: Place::local(l_opt0),
            next_bb: bbs[cur],
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    let cbb = bbs[cur];
    cur += 1;
    tf.push_stmt(
        cbb,
        MirStmt::Assign(
            Place::local(l_opt_exp),
            Rvalue::WrapOption(Some(Operand::Const(MirConst::Str("ZERO".into())))),
        ),
    );
    tf.push_stmt(
        cbb,
        MirStmt::Assign(
            Place::local(l_b7),
            Rvalue::Binary(
                BinaryOp::Eq,
                Operand::Move(Place::local(l_opt0)),
                Operand::Move(Place::local(l_opt_exp)),
            ),
        ),
    );
    tf.set_terminator(
        cbb,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "assert".into(),
            },
            args: vec![MirArg {
                operand: Operand::Move(Place::local(l_b7)),
                inout_place: None,
            }],
            dst: Place::local(l_u),
            next_bb: bbs[cur],
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    // Vec.get(99) == None
    let cbb = bbs[cur];
    cur += 1;
    tf.set_terminator(
        cbb,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "Vec".into(),
                method: "get".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Copy(Place::local(l_vec)),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Const(MirConst::Int(99, Ty::Prim(PrimTy::Usize))),
                    inout_place: None,
                },
            ],
            dst: Place::local(l_opt1),
            next_bb: bbs[cur],
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    let cbb = bbs[cur];
    cur += 1;
    tf.push_stmt(
        cbb,
        MirStmt::Assign(Place::local(l_opt_exp), Rvalue::WrapOption(None)),
    );
    tf.push_stmt(
        cbb,
        MirStmt::Assign(
            Place::local(l_b8),
            Rvalue::Binary(
                BinaryOp::Eq,
                Operand::Move(Place::local(l_opt1)),
                Operand::Move(Place::local(l_opt_exp)),
            ),
        ),
    );
    tf.set_terminator(
        cbb,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "assert".into(),
            },
            args: vec![MirArg {
                operand: Operand::Move(Place::local(l_b8)),
                inout_place: None,
            }],
            dst: Place::local(l_u),
            next_bb: bbs[cur],
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    // Vec.as_slice -> Slice.split_at(1) -> Slice.get(0) on right half == Some("two")
    let cbb = bbs[cur];
    cur += 1;
    tf.set_terminator(
        cbb,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "Vec".into(),
                method: "as_slice".into(),
            },
            args: vec![MirArg {
                operand: Operand::Copy(Place::local(l_vec)),
                inout_place: None,
            }],
            dst: Place::local(l_sl),
            next_bb: bbs[cur],
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    let cbb = bbs[cur];
    cur += 1;
    tf.set_terminator(
        cbb,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "Slice".into(),
                method: "split_at".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Move(Place::local(l_sl)),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Const(MirConst::Int(1, Ty::Prim(PrimTy::Usize))),
                    inout_place: None,
                },
            ],
            dst: Place::local(l_split),
            next_bb: bbs[cur],
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    let cbb = bbs[cur];
    cur += 1;
    tf.set_terminator(
        cbb,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "Slice".into(),
                method: "get".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Copy(
                        Place::local(l_split).with_projection(faro_mir::Projection::TupleIndex(1)),
                    ),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Const(MirConst::Int(0, Ty::Prim(PrimTy::Usize))),
                    inout_place: None,
                },
            ],
            dst: Place::local(l_sl_opt),
            next_bb: bbs[cur],
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    // Shared.new + Shared.copy + equality
    let cbb = bbs[cur];
    cur += 1;
    tf.push_stmt(
        cbb,
        MirStmt::Assign(
            Place::local(l_opt_exp),
            Rvalue::WrapOption(Some(Operand::Const(MirConst::Str("two".into())))),
        ),
    );
    tf.push_stmt(
        cbb,
        MirStmt::Assign(
            Place::local(l_b9),
            Rvalue::Binary(
                BinaryOp::Eq,
                Operand::Move(Place::local(l_sl_opt)),
                Operand::Move(Place::local(l_opt_exp)),
            ),
        ),
    );
    tf.set_terminator(
        cbb,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "assert".into(),
            },
            args: vec![MirArg {
                operand: Operand::Move(Place::local(l_b9)),
                inout_place: None,
            }],
            dst: Place::local(l_u),
            next_bb: bbs[cur],
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    let cbb = bbs[cur];
    cur += 1;
    tf.set_terminator(
        cbb,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "Shared".into(),
                method: "new".into(),
            },
            args: vec![MirArg {
                operand: Operand::Const(MirConst::Str("shared_rc".into())),
                inout_place: None,
            }],
            dst: Place::local(l_sh1),
            next_bb: bbs[cur],
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    let cbb = bbs[cur];
    cur += 1;
    tf.set_terminator(
        cbb,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "Shared".into(),
                method: "copy".into(),
            },
            args: vec![MirArg {
                operand: Operand::Copy(Place::local(l_sh1)),
                inout_place: None,
            }],
            dst: Place::local(l_sh2),
            next_bb: bbs[cur],
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    // Final block: Shared equality & prim min/max/abs
    let cbb = bbs[cur];
    let bb_end = tf.alloc_block();
    tf.push_stmt(
        cbb,
        MirStmt::Assign(
            Place::local(l_b10),
            Rvalue::Binary(
                BinaryOp::Eq,
                Operand::Move(Place::local(l_sh1)),
                Operand::Move(Place::local(l_sh2)),
            ),
        ),
    );
    tf.set_terminator(
        cbb,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "i64".into(),
                method: "min".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Const(MirConst::Int(10, Ty::Prim(PrimTy::I64))),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Const(MirConst::Int(-3, Ty::Prim(PrimTy::I64))),
                    inout_place: None,
                },
            ],
            dst: Place::local(l_min),
            next_bb: bb_end,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    let bb_end2 = tf.alloc_block();
    let bb_end3 = tf.alloc_block();
    let bb_end4 = tf.alloc_block();
    let bb_done = tf.alloc_block();
    tf.set_terminator(
        bb_end,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "i64".into(),
                method: "max".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Copy(Place::local(l_min)),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Const(MirConst::Int(7, Ty::Prim(PrimTy::I64))),
                    inout_place: None,
                },
            ],
            dst: Place::local(l_max),
            next_bb: bb_end2,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    tf.set_terminator(
        bb_end2,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "i64".into(),
                method: "abs".into(),
            },
            args: vec![MirArg {
                operand: Operand::Move(Place::local(l_min)),
                inout_place: None,
            }],
            dst: Place::local(l_abs),
            next_bb: bb_end3,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    let l_sum = tf.alloc_local(None, Ty::Prim(PrimTy::I64), false, false);
    let l_chk = tf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let l_both = tf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    tf.push_stmt(
        bb_end3,
        MirStmt::Assign(
            Place::local(l_sum),
            Rvalue::Binary(
                BinaryOp::Add,
                Operand::Move(Place::local(l_max)),
                Operand::Move(Place::local(l_abs)),
            ),
        ),
    );
    tf.push_stmt(
        bb_end3,
        MirStmt::Assign(
            Place::local(l_chk),
            Rvalue::Binary(
                BinaryOp::Eq,
                Operand::Move(Place::local(l_sum)),
                Operand::Const(MirConst::Int(10, Ty::Prim(PrimTy::I64))),
            ),
        ),
    );
    tf.push_stmt(
        bb_end3,
        MirStmt::Assign(
            Place::local(l_both),
            Rvalue::Binary(
                BinaryOp::And,
                Operand::Move(Place::local(l_b10)),
                Operand::Move(Place::local(l_chk)),
            ),
        ),
    );
    tf.set_terminator(
        bb_end3,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "assert".into(),
            },
            args: vec![MirArg {
                operand: Operand::Move(Place::local(l_both)),
                inout_place: None,
            }],
            dst: Place::local(l_u),
            next_bb: bb_end4,
            unwind_fail_bb: None,
            span: sp,
        },
    );
    tf.set_terminator(bb_end4, Terminator::Return(Operand::Const(MirConst::Unit)));
    prog.alloc_fn(tf);

    let (mir_c, mir_out) = compile_and_run_c11_pedantic(
        "mir_builtins_extra",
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
    );
    assert_eq!(
        mir_out.status.code(),
        Some(0),
        "mir_builtins_extra failed (status {:?}):\nstderr: {}\nC:\n{}",
        mir_out.status.code(),
        String::from_utf8_lossy(&mir_out.stderr),
        mir_c
    );
    let _ = bb_done;
}

fn far_not() -> faro_syntax::ast::UnaryOp {
    faro_syntax::ast::UnaryOp::Not
}

#[test]
fn diff_builtins_vec_map_store_and_cow_zero_leaks() {
    let src = r#"
pub struct Node {
    pub id: i64,
    pub label: String,
    pub next: Option<Handle<Node>>,
}

pub struct Counter {
    pub count: i64,
    pub tag: String,
}

pub struct I64Cell {
    pub v: i64,
}

pub struct StrCell {
    pub v: String,
}

fn sum_vec(v: Vec<i64>) -> i64 {
    let mut total: i64 = 0
    let mut i: usize = 0
    while i < v.len() {
        total = total + v[i]
        i = i + 1
    }
    return total
}

fn push_with_try(inout v: Vec<String>, take item: String) -> () ! AllocErr {
    v.try_push(item)?
    return ()
}

fn dyn_label(prefix: str, n: i64) -> String {
    return String.concat([prefix, "-", n.to_string().as_str()])
}

@test
pub fn test_vec_i64_and_string_cow() uses [Alloc] {
    let mut vi: Vec<I64Cell> = Vec.with_capacity(4)
    assert(vi.is_empty())
    vi.push(I64Cell(v: 10))
    vi.push(I64Cell(v: 20))
    vi.push(I64Cell(v: 30))
    assert(vi.len() == 3)
    assert(!vi.is_empty())
    assert(vi.at(1).v == 20)
    vi.at_mut(1).v = 25
    assert(vi[1].v == 25)
    vi.swap(0, 2)
    assert(vi[0].v == 30 && vi[2].v == 10)
    let taken: I64Cell = vi.take_at(1)
    assert(taken.v == 25)
    assert(vi.pop() == Some(I64Cell(v: 10)))
    assert(vi.pop() == Some(I64Cell(v: 30)))
    assert(vi.pop() == None)

    let mut vs: Vec<String> = Vec.new()
    vs.push(dyn_label("item", 1))
    vs.push(dyn_label("item", 2))
    let try_res = push_with_try(inout vs, dyn_label("item", 3))
    assert(try_res == Ok(()))
    assert(vs.len() == 3)

    // CoW isolation: copy + shared alias mutation leaves original intact
    let mut vs_copy: Vec<String> = vs.copy()
    vs_copy.push(dyn_label("item", 4))
    assert(vs.len() == 3)
    assert(vs_copy.len() == 4)
    assert(vs[2] == "item-3")
    assert(vs_copy[3] == "item-4")

    // Mutate via slice and clear
    let sl: Slice<String> = vs.as_slice()
    assert(sl.len() == 3)
    assert(sl[0] == "item-1")
    assert(vs_copy.pop() == Some("item-4"))
    assert(vs_copy.take_at(0) == "item-1")
    vs_copy.clear()
    assert(vs_copy.is_empty())
    assert(vs.len() == 3)
    assert(sum_vec([1, 2, 3, 4]) == 10)
}

@test
pub fn test_map_string_and_composite_keys_cow() uses [Alloc] {
    let mut mi: Map<String, I64Cell> = Map.new()
    assert(mi.is_empty())
    assert(mi.len() == 0)
    assert(mi.insert("alpha", I64Cell(v: 10)) == None)
    assert(mi.insert("beta", I64Cell(v: 20)) == None)
    assert(mi.insert("alpha", I64Cell(v: 99)) == Some(I64Cell(v: 10)))
    assert(mi.len() == 2)
    assert(mi.contains("alpha"))
    assert(!mi.contains("gamma"))
    match mi.get("alpha") {
        Some(r) => assert(r.v == 99),
        None => assert(false),
    }
    assert(mi.get("missing") == None)

    let mut mi_copy: Map<String, I64Cell> = mi.copy()
    assert(mi_copy.remove("alpha") == Some(I64Cell(v: 99)))
    assert(mi_copy.remove("alpha") == None)
    assert(mi.contains("alpha"))
    assert(!mi_copy.contains("alpha"))

    let mut ms: Map<String, StrCell> = Map.new()
    assert(ms.insert(dyn_label("k", 1), StrCell(v: dyn_label("v", 1))) == None)
    assert(ms.insert(dyn_label("k", 1), StrCell(v: dyn_label("v", 2))) == Some(StrCell(v: "v-1")))
    assert(ms.insert(dyn_label("k", 2), StrCell(v: dyn_label("v", 3))) == None)
    match ms.get("k-1") {
        Some(r) => assert(r.v == "v-2"),
        None => assert(false),
    }
    assert(ms.remove("k-2") == Some(StrCell(v: "v-3")))
    assert(ms.len() == 1)

    // Composite tuple key (String, i64) with potential struct padding
    let mut mk: Map<(String, i64), StrCell> = Map.new()
    assert(mk.insert((dyn_label("p", 1), 7), StrCell(v: "seven")) == None)
    assert(mk.insert((dyn_label("p", 1), 8), StrCell(v: "eight")) == None)
    assert(mk.contains(("p-1", 7)))
    assert(!mk.contains(("p-1", 9)))
    match mk.get(("p-1", 8)) {
        Some(r) => assert(r.v == "eight"),
        None => assert(false),
    }
    assert(mk.remove(("p-1", 7)) == Some(StrCell(v: "seven")))
    assert(mk.len() == 1)
}

@test
pub fn test_store_and_shared_cow() uses [Alloc] {
    let mut store: Store<Node> = Store.new()
    assert(store.is_empty())
    assert(store.len() == 0)

    let h1: Handle<Node> = store.insert(Node(id: 1, label: dyn_label("node", 1), next: None))
    let h2: Handle<Node> = store.insert(Node(id: 2, label: dyn_label("node", 2), next: Some(h1)))
    assert(store.len() == 2)
    assert(store.contains(h1))
    assert(store.contains(h2))

    match store.get(h2) {
        Some(r) => {
            assert(r.id == 2)
            assert(r.label == "node-2")
            assert(r.next == Some(h1))
        },
        None => assert(false),
    }

    match store.get_mut(h1) {
        Some(mr) => {
            mr.label = dyn_label("updated", 1)
            mr.id = 101
        },
        None => assert(false),
    }
    match store.get(h1) {
        Some(r) => {
            assert(r.id == 101)
            assert(r.label == "updated-1")
        },
        None => assert(false),
    }

    let hs: Vec<Handle<Node>> = store.handles()
    assert(hs.len() == 2)

    // Remove h1 -> returns Some(Node), stale handle must return None and !contains
    let removed = store.remove(h1)
    match removed {
        Some(n) => {
            assert(n.id == 101)
            assert(n.label == "updated-1")
        },
        None => assert(false),
    }
    assert(!store.contains(h1))
    assert(store.get(h1) == None)
    match store.get_mut(h1) {
        Some(_) => assert(false),
        None => assert(true),
    }
    assert(store.remove(h1) == None)
    assert(store.len() == 1)

    // Reinsert recycles slot with incremented generation; old h1 stays stale!
    let h3: Handle<Node> = store.insert(Node(id: 3, label: "recycled", next: None))
    assert(!store.contains(h1))
    assert(store.contains(h3))
    assert(store.len() == 2)

    // Shared<Counter>: unique in-place update + try_new + get
    let sh1: Shared<Counter> = Shared.new(Counter(count: 5, tag: dyn_label("sh", 1)))
    assert(sh1.get().count == 5)
    assert(sh1.get().tag == "sh-1")
    let sh2: Shared<Counter> = Shared.update(sh1, |inout c| {
        c.count = c.count + 10
        c.tag = "updated_shared"
    })
    assert(sh2.get().count == 15)
    assert(sh2.get().tag == "updated_shared")

    let sh_try = Shared.try_new(StrCell(v: dyn_label("try", 7)))
    match sh_try {
        Ok(sh_s) => assert(sh_s.get().v == "try-7"),
        Err(_) => assert(false),
    }

    // Shared<Counter> CoW when RC == 2: updating one handle leaves the other isolated
    let sh_orig: Shared<Counter> = Shared.new(Counter(count: 100, tag: dyn_label("cow", 1)))
    let sh_pair: (Shared<Counter>, Shared<Counter>) = (sh_orig, sh_orig)
    let (p0, p1) = sh_pair
    let sh_cow: Shared<Counter> = Shared.update(p1, |inout c| {
        c.count = c.count + 50
        c.tag = dyn_label("cow", 2)
    })
    assert(p0.get().count == 100)
    assert(p0.get().tag == "cow-1")
    assert(sh_cow.get().count == 150)
    assert(sh_cow.get().tag == "cow-2")
}
"#;
    assert_differential_tests_pass("builtins_vec_map_store_faro", src);
    let mir = lower_faro_src("builtins_vec_map_store_pedantic", src);
    let (c_src, out) = compile_and_run_c11_pedantic(
        "builtins_vec_map_store_pedantic",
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
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "pedantic builtins_vec_map_store failed (status {:?}):\nstderr: {}\nC:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr),
        c_src
    );
}

#[test]
fn diff_reviewer_mut_slice_set_strings_zero_leaks() {
    // MutSlice.set on MutSlice<String> with both a dead (moved) and a live (duped)
    // replacement String must execute with zero leaks under ISO C11 pedantic + check_leaks.
    let sp = Span::new("mut_slice_set.faro", 0, 1);
    let mut prog = MirProgram::new();

    let vec_str_ty = Ty::Named {
        name: "Vec".into(),
        args: vec![Ty::Prim(PrimTy::String)],
    };
    let mut_slice_str_ty = Ty::Named {
        name: "MutSlice".into(),
        args: vec![Ty::Prim(PrimTy::String)],
    };
    let slice_str_ty = Ty::Named {
        name: "Slice".into(),
        args: vec![Ty::Prim(PrimTy::String)],
    };
    let opt_str_ty = Ty::Named {
        name: "Option".into(),
        args: vec![Ty::Prim(PrimTy::String)],
    };

    let mut tf = MirFn::new(
        "test_mut_slice_set_strings",
        "mut_slice_set.faro",
        Ty::Prim(PrimTy::Unit),
        sp.clone(),
    );
    tf.is_test = true;

    let l_vec = tf.alloc_local(Some("v".into()), vec_str_ty, false, true);
    let l_ms = tf.alloc_local(Some("ms".into()), mut_slice_str_ty, false, true);
    let l_arr = tf.alloc_local(None, slice_str_ty, false, false);
    let l_s0 = tf.alloc_local(None, Ty::Prim(PrimTy::String), false, false);
    let l_s1 = tf.alloc_local(None, Ty::Prim(PrimTy::String), false, false);
    let l_dead = tf.alloc_local(
        Some("dead_s".into()),
        Ty::Prim(PrimTy::String),
        false,
        false,
    );
    let l_live = tf.alloc_local(
        Some("live_s".into()),
        Ty::Prim(PrimTy::String),
        false,
        false,
    );
    let l_opt0 = tf.alloc_local(None, opt_str_ty.clone(), false, false);
    let l_opt1 = tf.alloc_local(None, opt_str_ty.clone(), false, false);
    let l_exp = tf.alloc_local(None, opt_str_ty, false, false);
    let l_b0 = tf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let l_b1 = tf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let l_b2 = tf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let l_u = tf.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);

    let b_new = tf.entry_block();
    let b_push0 = tf.alloc_block();
    let b_push1 = tf.alloc_block();
    let b_ms = tf.alloc_block();
    let b_dead_concat = tf.alloc_block();
    let b_set0 = tf.alloc_block();
    let b_live_concat = tf.alloc_block();
    let b_set1 = tf.alloc_block();
    let b_get0 = tf.alloc_block();
    let b_get1 = tf.alloc_block();
    let b_check = tf.alloc_block();
    let b_ret = tf.alloc_block();

    // v = Vec.new()
    tf.set_terminator(
        b_new,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "Vec".into(),
                method: "new".into(),
            },
            args: Vec::new(),
            dst: Place::local(l_vec),
            next_bb: b_push0,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    // s0 = String.concat(["init", "-0"]); v.push(s0)
    tf.push_stmt(
        b_push0,
        MirStmt::Assign(
            Place::local(l_arr),
            Rvalue::Array(vec![
                Operand::Const(MirConst::Str("init".into())),
                Operand::Const(MirConst::Str("-0".into())),
            ]),
        ),
    );
    tf.set_terminator(
        b_push0,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "String".into(),
                method: "concat".into(),
            },
            args: vec![MirArg {
                operand: Operand::Move(Place::local(l_arr)),
                inout_place: None,
            }],
            dst: Place::local(l_s0),
            next_bb: b_push1,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    let b_push1_call = tf.alloc_block();
    tf.set_terminator(
        b_push1,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "Vec".into(),
                method: "push".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Copy(Place::local(l_vec)),
                    inout_place: Some(Place::local(l_vec)),
                },
                MirArg {
                    operand: Operand::Move(Place::local(l_s0)),
                    inout_place: None,
                },
            ],
            dst: Place::local(l_u),
            next_bb: b_push1_call,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    // s1 = String.concat(["init", "-1"]); v.push(s1)
    let b_push1_do = tf.alloc_block();
    tf.push_stmt(
        b_push1_call,
        MirStmt::Assign(
            Place::local(l_arr),
            Rvalue::Array(vec![
                Operand::Const(MirConst::Str("init".into())),
                Operand::Const(MirConst::Str("-1".into())),
            ]),
        ),
    );
    tf.set_terminator(
        b_push1_call,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "String".into(),
                method: "concat".into(),
            },
            args: vec![MirArg {
                operand: Operand::Move(Place::local(l_arr)),
                inout_place: None,
            }],
            dst: Place::local(l_s1),
            next_bb: b_push1_do,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    tf.set_terminator(
        b_push1_do,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "Vec".into(),
                method: "push".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Copy(Place::local(l_vec)),
                    inout_place: Some(Place::local(l_vec)),
                },
                MirArg {
                    operand: Operand::Move(Place::local(l_s1)),
                    inout_place: None,
                },
            ],
            dst: Place::local(l_u),
            next_bb: b_ms,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    // ms = v.as_mut_slice()
    tf.set_terminator(
        b_ms,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "Vec".into(),
                method: "as_mut_slice".into(),
            },
            args: vec![MirArg {
                operand: Operand::Copy(Place::local(l_vec)),
                inout_place: Some(Place::local(l_vec)),
            }],
            dst: Place::local(l_ms),
            next_bb: b_dead_concat,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    // dead_s = String.concat(["dead", "-repl"]); MutSlice.set(inout ms, 0, Move(dead_s))
    tf.push_stmt(
        b_dead_concat,
        MirStmt::Assign(
            Place::local(l_arr),
            Rvalue::Array(vec![
                Operand::Const(MirConst::Str("dead".into())),
                Operand::Const(MirConst::Str("-repl".into())),
            ]),
        ),
    );
    tf.set_terminator(
        b_dead_concat,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "String".into(),
                method: "concat".into(),
            },
            args: vec![MirArg {
                operand: Operand::Move(Place::local(l_arr)),
                inout_place: None,
            }],
            dst: Place::local(l_dead),
            next_bb: b_set0,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    tf.set_terminator(
        b_set0,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "MutSlice".into(),
                method: "set".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Copy(Place::local(l_ms)),
                    inout_place: Some(Place::local(l_ms)),
                },
                MirArg {
                    operand: Operand::Const(MirConst::Int(0, Ty::Prim(PrimTy::Usize))),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Move(Place::local(l_dead)),
                    inout_place: None,
                },
            ],
            dst: Place::local(l_u),
            next_bb: b_live_concat,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    // live_s = String.concat(["live", "-repl"]); MutSlice.set(inout ms, 1, Copy(live_s))
    tf.push_stmt(
        b_live_concat,
        MirStmt::Assign(
            Place::local(l_arr),
            Rvalue::Array(vec![
                Operand::Const(MirConst::Str("live".into())),
                Operand::Const(MirConst::Str("-repl".into())),
            ]),
        ),
    );
    tf.set_terminator(
        b_live_concat,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "String".into(),
                method: "concat".into(),
            },
            args: vec![MirArg {
                operand: Operand::Move(Place::local(l_arr)),
                inout_place: None,
            }],
            dst: Place::local(l_live),
            next_bb: b_set1,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    tf.set_terminator(
        b_set1,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "MutSlice".into(),
                method: "set".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Copy(Place::local(l_ms)),
                    inout_place: Some(Place::local(l_ms)),
                },
                MirArg {
                    operand: Operand::Const(MirConst::Int(1, Ty::Prim(PrimTy::Usize))),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Copy(Place::local(l_live)),
                    inout_place: None,
                },
            ],
            dst: Place::local(l_u),
            next_bb: b_get0,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    // Read back Vec[0], Vec[1], and verify live_s is still intact.
    tf.set_terminator(
        b_get0,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "Vec".into(),
                method: "get".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Copy(Place::local(l_vec)),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Const(MirConst::Int(0, Ty::Prim(PrimTy::Usize))),
                    inout_place: None,
                },
            ],
            dst: Place::local(l_opt0),
            next_bb: b_get1,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    tf.set_terminator(
        b_get1,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "Vec".into(),
                method: "get".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Move(Place::local(l_vec)),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Const(MirConst::Int(1, Ty::Prim(PrimTy::Usize))),
                    inout_place: None,
                },
            ],
            dst: Place::local(l_opt1),
            next_bb: b_check,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    tf.push_stmt(
        b_check,
        MirStmt::Assign(
            Place::local(l_exp),
            Rvalue::WrapOption(Some(Operand::Const(MirConst::Str("dead-repl".into())))),
        ),
    );
    tf.push_stmt(
        b_check,
        MirStmt::Assign(
            Place::local(l_b0),
            Rvalue::Binary(
                BinaryOp::Eq,
                Operand::Move(Place::local(l_opt0)),
                Operand::Move(Place::local(l_exp)),
            ),
        ),
    );
    tf.push_stmt(
        b_check,
        MirStmt::Assign(
            Place::local(l_exp),
            Rvalue::WrapOption(Some(Operand::Const(MirConst::Str("live-repl".into())))),
        ),
    );
    tf.push_stmt(
        b_check,
        MirStmt::Assign(
            Place::local(l_b1),
            Rvalue::Binary(
                BinaryOp::Eq,
                Operand::Move(Place::local(l_opt1)),
                Operand::Move(Place::local(l_exp)),
            ),
        ),
    );
    tf.push_stmt(
        b_check,
        MirStmt::Assign(
            Place::local(l_b2),
            Rvalue::Binary(
                BinaryOp::Eq,
                Operand::Move(Place::local(l_live)),
                Operand::Const(MirConst::Str("live-repl".into())),
            ),
        ),
    );
    let l_b01 = tf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let l_ball = tf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    tf.push_stmt(
        b_check,
        MirStmt::Assign(
            Place::local(l_b01),
            Rvalue::Binary(
                BinaryOp::And,
                Operand::Move(Place::local(l_b0)),
                Operand::Move(Place::local(l_b1)),
            ),
        ),
    );
    tf.push_stmt(
        b_check,
        MirStmt::Assign(
            Place::local(l_ball),
            Rvalue::Binary(
                BinaryOp::And,
                Operand::Move(Place::local(l_b01)),
                Operand::Move(Place::local(l_b2)),
            ),
        ),
    );
    tf.set_terminator(
        b_check,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "assert".into(),
            },
            args: vec![MirArg {
                operand: Operand::Move(Place::local(l_ball)),
                inout_place: None,
            }],
            dst: Place::local(l_u),
            next_bb: b_ret,
            unwind_fail_bb: None,
            span: sp,
        },
    );
    tf.set_terminator(b_ret, Terminator::Return(Operand::Const(MirConst::Unit)));
    prog.alloc_fn(tf);

    let (c_src, out) = compile_and_run_c11_pedantic(
        "mut_slice_set_strings",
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
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "mut_slice_set_strings failed (status {:?}):\nstderr: {}\nC:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr),
        c_src
    );
    assert!(
        c_src.contains("faro_str_dup(") && c_src.contains("faro_str_drop("),
        "expected faro_str_dup/drop for live & overwritten String in MutSlice.set:\n{c_src}"
    );
}

#[test]
fn diff_reviewer_str_slice_utf8_trap_and_parse_i64() {
    let parse_src = r#"
@test
pub fn test_parse_i64_boundaries() uses [Alloc] {
    let s_min: String = String.concat(["-9223372036854775", "808"])
    let s_ovf: String = String.concat(["-9223372036854775", "809"])
    let min_i64: i64 = -9223372036854775807 - 1
    assert(s_min.as_str().parse_i64() == Some(min_i64))
    assert(s_ovf.as_str().parse_i64() == None)
}
"#;
    assert_differential_tests_pass("parse_i64_boundaries_diff", parse_src);
    let parse_mir = lower_faro_src("parse_i64_boundaries_pedantic", parse_src);
    let (parse_c, parse_out) = compile_and_run_c11_pedantic(
        "parse_i64_boundaries_pedantic",
        &parse_mir,
        &CodegenOptions {
            emit_main: false,
            emit_tests: true,
            check_leaks: true,
            contract_mode: ContractMode::All,
            test_filter: None,
            freestanding: false,
            ..Default::default()
        },
    );
    assert_eq!(
        parse_out.status.code(),
        Some(0),
        "parse_i64_boundaries failed (status {:?}):\nstderr: {}\nC:\n{}",
        parse_out.status.code(),
        String::from_utf8_lossy(&parse_out.stderr),
        parse_c
    );

    // UTF-8 continuation-byte boundary traps on start/end indices must trap in both faro-mir and C11 (exit 101).
    for (label, call_expr) in [
        ("utf8_slice_end_trap", r#"s.as_str().slice(0, 1)"#),
        ("utf8_slice_start_trap", r#"s.as_str().slice(1, 2)"#),
    ] {
        let trap_src = format!(
            r#"
@test
pub fn test_utf8_trap() uses [Alloc] {{
    let s: String = "é"
    let _bad = {call_expr}
}}
"#
        );
        let mir = lower_faro_src(label, &trap_src);
        let mut interp = Interpreter::new(mir.clone(), RuntimeConfig::default());
        let report = interp.run_tests(None);
        assert!(
            !report.ok && report.failed == 1,
            "expected faro-mir UTF-8 slice trap for {label}, got {report:#?}"
        );

        let (c_src, out) = compile_and_run_c11_pedantic(
            label,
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
        );
        assert_eq!(
            out.status.code(),
            Some(101),
            "expected native exit code 101 for {label}, got {:?}\nstderr: {}\nC:\n{}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr),
            c_src
        );
    }
}

#[test]
fn diff_reviewer_forall_exists_empty_reversed_and_string_capture() {
    let sp = Span::new("quant_edge.faro", 0, 1);
    let mut prog = MirProgram::new();

    // Stateless predicate fn(i: i64) -> bool { i > 100 }
    let mut pred_gt = MirFn::new(
        "pred_gt",
        "quant_edge.faro",
        Ty::Prim(PrimTy::Bool),
        sp.clone(),
    );
    let p_i = pred_gt.alloc_local(Some("i".into()), Ty::Prim(PrimTy::I64), false, false);
    pred_gt.params.push(MirParam {
        local: p_i,
        name: "i".into(),
        mode: ParamMode::Borrow,
        ty: Ty::Prim(PrimTy::I64),
    });
    let p_res = pred_gt.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let pb0 = pred_gt.entry_block();
    pred_gt.push_stmt(
        pb0,
        MirStmt::Assign(
            Place::local(p_res),
            Rvalue::Binary(
                BinaryOp::Gt,
                Operand::Copy(Place::local(p_i)),
                Operand::Const(MirConst::Int(100, Ty::Prim(PrimTy::I64))),
            ),
        ),
    );
    pred_gt.set_terminator(pb0, Terminator::Return(Operand::Move(Place::local(p_res))));
    let pred_gt_id = prog.alloc_fn(pred_gt);

    // String-capturing predicate: fn(tag: String, i: i64) -> bool { tag == "kept-tag" && i >= 0 }
    let mut pred_str_cap = MirFn::new(
        "pred_str_cap",
        "quant_edge.faro",
        Ty::Prim(PrimTy::Bool),
        sp.clone(),
    );
    let c_tag =
        pred_str_cap.alloc_local(Some("tag".into()), Ty::Prim(PrimTy::String), false, false);
    let c_idx = pred_str_cap.alloc_local(Some("i".into()), Ty::Prim(PrimTy::I64), false, false);
    pred_str_cap.params.push(MirParam {
        local: c_tag,
        name: "tag".into(),
        mode: ParamMode::Borrow,
        ty: Ty::Prim(PrimTy::String),
    });
    pred_str_cap.params.push(MirParam {
        local: c_idx,
        name: "i".into(),
        mode: ParamMode::Borrow,
        ty: Ty::Prim(PrimTy::I64),
    });
    let c_b_eq = pred_str_cap.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let c_b_ge = pred_str_cap.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let c_b_and = pred_str_cap.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let cb0 = pred_str_cap.entry_block();
    pred_str_cap.push_stmt(
        cb0,
        MirStmt::Assign(
            Place::local(c_b_eq),
            Rvalue::Binary(
                BinaryOp::Eq,
                Operand::Copy(Place::local(c_tag)),
                Operand::Const(MirConst::Str("kept-tag".into())),
            ),
        ),
    );
    pred_str_cap.push_stmt(
        cb0,
        MirStmt::Assign(
            Place::local(c_b_ge),
            Rvalue::Binary(
                BinaryOp::Ge,
                Operand::Copy(Place::local(c_idx)),
                Operand::Const(MirConst::Int(0, Ty::Prim(PrimTy::I64))),
            ),
        ),
    );
    pred_str_cap.push_stmt(
        cb0,
        MirStmt::Assign(
            Place::local(c_b_and),
            Rvalue::Binary(
                BinaryOp::And,
                Operand::Move(Place::local(c_b_eq)),
                Operand::Move(Place::local(c_b_ge)),
            ),
        ),
    );
    pred_str_cap.set_terminator(
        cb0,
        Terminator::Return(Operand::Move(Place::local(c_b_and))),
    );
    let pred_str_cap_id = prog.alloc_fn(pred_str_cap);

    let fn_ty = Ty::Fn {
        params: vec![(ParamMode::Borrow, Ty::Prim(PrimTy::I64))],
        ret: Box::new(faro_types::ty::RetTy::pure(Ty::Prim(PrimTy::Bool))),
        uses: Vec::new(),
    };
    let slice_str_ty = Ty::Named {
        name: "Slice".into(),
        args: vec![Ty::Prim(PrimTy::String)],
    };

    let mut tf = MirFn::new(
        "test_quant_empty_reversed_and_cap",
        "quant_edge.faro",
        Ty::Prim(PrimTy::Unit),
        sp.clone(),
    );
    tf.is_test = true;

    let rng_empty = tf.alloc_local(
        None,
        Ty::Range(Box::new(Ty::Prim(PrimTy::I64))),
        false,
        false,
    );
    let rng_rev = tf.alloc_local(
        None,
        Ty::Range(Box::new(Ty::Prim(PrimTy::I64))),
        false,
        false,
    );
    let rng_nonempty = tf.alloc_local(
        None,
        Ty::Range(Box::new(Ty::Prim(PrimTy::I64))),
        false,
        false,
    );
    let l_arr = tf.alloc_local(None, slice_str_ty, false, false);
    let l_cap = tf.alloc_local(Some("tag".into()), Ty::Prim(PrimTy::String), false, false);
    let l_cl = tf.alloc_local(None, fn_ty, false, false);
    let l_fa_empty = tf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let l_fa_rev = tf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let l_ex_empty = tf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let l_ex_rev = tf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let l_fa_cap = tf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let l_ex_cap = tf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let l_cap_ok = tf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let l_u = tf.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);

    let b0 = tf.entry_block();
    let b1 = tf.alloc_block();
    let b2 = tf.alloc_block();
    let b3 = tf.alloc_block();
    let b4 = tf.alloc_block();
    let b5 = tf.alloc_block();
    let b6 = tf.alloc_block();
    let b7 = tf.alloc_block();
    let b8 = tf.alloc_block();

    // Heap-allocate `tag = String.concat(["kept", "-tag"])`
    tf.push_stmt(
        b0,
        MirStmt::Assign(
            Place::local(rng_empty),
            Rvalue::Binary(
                BinaryOp::Range,
                Operand::Const(MirConst::Int(5, Ty::Prim(PrimTy::I64))),
                Operand::Const(MirConst::Int(5, Ty::Prim(PrimTy::I64))),
            ),
        ),
    );
    tf.push_stmt(
        b0,
        MirStmt::Assign(
            Place::local(rng_rev),
            Rvalue::Binary(
                BinaryOp::Range,
                Operand::Const(MirConst::Int(5, Ty::Prim(PrimTy::I64))),
                Operand::Const(MirConst::Int(2, Ty::Prim(PrimTy::I64))),
            ),
        ),
    );
    tf.push_stmt(
        b0,
        MirStmt::Assign(
            Place::local(rng_nonempty),
            Rvalue::Binary(
                BinaryOp::Range,
                Operand::Const(MirConst::Int(0, Ty::Prim(PrimTy::I64))),
                Operand::Const(MirConst::Int(3, Ty::Prim(PrimTy::I64))),
            ),
        ),
    );
    tf.push_stmt(
        b0,
        MirStmt::Assign(
            Place::local(l_arr),
            Rvalue::Array(vec![
                Operand::Const(MirConst::Str("kept".into())),
                Operand::Const(MirConst::Str("-tag".into())),
            ]),
        ),
    );
    tf.set_terminator(
        b0,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "String".into(),
                method: "concat".into(),
            },
            args: vec![MirArg {
                operand: Operand::Move(Place::local(l_arr)),
                inout_place: None,
            }],
            dst: Place::local(l_cap),
            next_bb: b1,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    // Build capturing closure keeping `l_cap` copied/live across quantifiers.
    tf.push_stmt(
        b1,
        MirStmt::Assign(
            Place::local(l_cl),
            Rvalue::Closure {
                fn_id: pred_str_cap_id,
                captures: vec![("tag".into(), Operand::Copy(Place::local(l_cap)))],
            },
        ),
    );
    tf.set_terminator(
        b1,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "forall".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Copy(Place::local(rng_empty)),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Const(MirConst::FnRef(pred_gt_id)),
                    inout_place: None,
                },
            ],
            dst: Place::local(l_fa_empty),
            next_bb: b2,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    tf.set_terminator(
        b2,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "forall".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Copy(Place::local(rng_rev)),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Const(MirConst::FnRef(pred_gt_id)),
                    inout_place: None,
                },
            ],
            dst: Place::local(l_fa_rev),
            next_bb: b3,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    tf.set_terminator(
        b3,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "exists".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Move(Place::local(rng_empty)),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Const(MirConst::FnRef(pred_gt_id)),
                    inout_place: None,
                },
            ],
            dst: Place::local(l_ex_empty),
            next_bb: b4,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    tf.set_terminator(
        b4,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "exists".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Move(Place::local(rng_rev)),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Const(MirConst::FnRef(pred_gt_id)),
                    inout_place: None,
                },
            ],
            dst: Place::local(l_ex_rev),
            next_bb: b5,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    tf.set_terminator(
        b5,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "forall".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Copy(Place::local(rng_nonempty)),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Copy(Place::local(l_cl)),
                    inout_place: None,
                },
            ],
            dst: Place::local(l_fa_cap),
            next_bb: b6,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    tf.set_terminator(
        b6,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "exists".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Move(Place::local(rng_nonempty)),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Move(Place::local(l_cl)),
                    inout_place: None,
                },
            ],
            dst: Place::local(l_ex_cap),
            next_bb: b7,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    // Combine all assertions into one boolean and call assert(...)
    let l_not_ex_empty = tf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let l_not_ex_rev = tf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let l_acc1 = tf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let l_acc2 = tf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let l_acc3 = tf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let l_acc4 = tf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let l_acc5 = tf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let l_acc6 = tf.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    tf.push_stmt(
        b7,
        MirStmt::Assign(
            Place::local(l_not_ex_empty),
            Rvalue::Unary(far_not(), Operand::Move(Place::local(l_ex_empty))),
        ),
    );
    tf.push_stmt(
        b7,
        MirStmt::Assign(
            Place::local(l_not_ex_rev),
            Rvalue::Unary(far_not(), Operand::Move(Place::local(l_ex_rev))),
        ),
    );
    tf.push_stmt(
        b7,
        MirStmt::Assign(
            Place::local(l_cap_ok),
            Rvalue::Binary(
                BinaryOp::Eq,
                Operand::Move(Place::local(l_cap)),
                Operand::Const(MirConst::Str("kept-tag".into())),
            ),
        ),
    );
    tf.push_stmt(
        b7,
        MirStmt::Assign(
            Place::local(l_acc1),
            Rvalue::Binary(
                BinaryOp::And,
                Operand::Move(Place::local(l_fa_empty)),
                Operand::Move(Place::local(l_fa_rev)),
            ),
        ),
    );
    tf.push_stmt(
        b7,
        MirStmt::Assign(
            Place::local(l_acc2),
            Rvalue::Binary(
                BinaryOp::And,
                Operand::Move(Place::local(l_acc1)),
                Operand::Move(Place::local(l_not_ex_empty)),
            ),
        ),
    );
    tf.push_stmt(
        b7,
        MirStmt::Assign(
            Place::local(l_acc3),
            Rvalue::Binary(
                BinaryOp::And,
                Operand::Move(Place::local(l_acc2)),
                Operand::Move(Place::local(l_not_ex_rev)),
            ),
        ),
    );
    tf.push_stmt(
        b7,
        MirStmt::Assign(
            Place::local(l_acc4),
            Rvalue::Binary(
                BinaryOp::And,
                Operand::Move(Place::local(l_acc3)),
                Operand::Move(Place::local(l_fa_cap)),
            ),
        ),
    );
    tf.push_stmt(
        b7,
        MirStmt::Assign(
            Place::local(l_acc5),
            Rvalue::Binary(
                BinaryOp::And,
                Operand::Move(Place::local(l_acc4)),
                Operand::Move(Place::local(l_ex_cap)),
            ),
        ),
    );
    tf.push_stmt(
        b7,
        MirStmt::Assign(
            Place::local(l_acc6),
            Rvalue::Binary(
                BinaryOp::And,
                Operand::Move(Place::local(l_acc5)),
                Operand::Move(Place::local(l_cap_ok)),
            ),
        ),
    );
    tf.set_terminator(
        b7,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "assert".into(),
            },
            args: vec![MirArg {
                operand: Operand::Move(Place::local(l_acc6)),
                inout_place: None,
            }],
            dst: Place::local(l_u),
            next_bb: b8,
            unwind_fail_bb: None,
            span: sp,
        },
    );
    tf.set_terminator(b8, Terminator::Return(Operand::Const(MirConst::Unit)));
    prog.alloc_fn(tf);

    let mut interp = Interpreter::new(prog.clone(), RuntimeConfig::default());
    let report = interp.run_tests(None);
    assert!(
        report.ok && report.passed == 1 && report.failed == 0,
        "faro-mir quant_edge failed: {report:#?}"
    );

    let (c_src, out) = compile_and_run_c11_pedantic(
        "quant_empty_rev_str_cap",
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
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "quant_empty_rev_str_cap failed (status {:?}):\nstderr: {}\nC:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr),
        c_src
    );
}

#[test]
fn diff_reviewer_nested_generic_vec_elem_ops_and_eq() {
    let src = r#"
fn dyn_s(prefix: str, n: i64) -> String {
    return String.concat([prefix, "-", n.to_string().as_str()])
}

@test
pub fn test_nested_vec_i64_and_string_same_program() uses [Alloc] {
    let mut vvi1: Vec<Vec<i64>> = Vec.new()
    vvi1.push([1, 2])
    vvi1.push([3, 4])

    let mut vvi2: Vec<Vec<i64>> = Vec.new()
    vvi2.push([1, 2])
    vvi2.push([3, 4])

    let mut vvi3: Vec<Vec<i64>> = Vec.new()
    vvi3.push([1, 99])
    vvi3.push([3, 4])

    assert(vvi1 == vvi2)
    assert(vvi1 != vvi3)

    let mut vvs1: Vec<Vec<String>> = Vec.new()
    vvs1.push([dyn_s("a", 1), dyn_s("b", 2)])
    vvs1.push([dyn_s("c", 3)])

    let mut vvs2: Vec<Vec<String>> = Vec.new()
    vvs2.push([dyn_s("a", 1), dyn_s("b", 2)])
    vvs2.push([dyn_s("c", 3)])

    let mut vvs3: Vec<Vec<String>> = Vec.new()
    vvs3.push([dyn_s("a", 1), dyn_s("diff", 9)])
    vvs3.push([dyn_s("c", 3)])

    assert(vvs1 == vvs2)
    assert(vvs1 != vvs3)

    let mut vvs_copy: Vec<Vec<String>> = vvs1.copy()
    assert(vvs_copy.pop() == Some(["c-3"]))
    assert(vvs_copy.len() == 1)
    assert(vvs1.len() == 2)
}
"#;
    assert_differential_tests_pass("nested_generic_vec_diff", src);
    let mir = lower_faro_src("nested_generic_vec_pedantic", src);
    let (c_src, out) = compile_and_run_c11_pedantic(
        "nested_generic_vec_pedantic",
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
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "nested_generic_vec_pedantic failed (status {:?}):\nstderr: {}\nC:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr),
        c_src
    );
    assert!(
        c_src.contains("faro_elem_ops_Vec_li64_g") && c_src.contains("faro_elem_ops_Vec_lstr_g"),
        "expected distinct FaroElemOps descriptors for Vec<i64> vs Vec<str>:\n{c_src}"
    );
    assert!(
        c_src.contains("faro_eq_vec_Vec_li64_g") && c_src.contains("faro_eq_vec_Vec_lstr_g"),
        "expected distinct structural equality helpers for Vec<Vec<i64>> vs Vec<Vec<str>>:\n{c_src}"
    );
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .to_path_buf()
}

fn assert_workspace_differential_tests_pass(
    label: &str,
    files: &[SourceFile],
    min_passed: usize,
) -> String {
    let checked = check_workspace_detailed(files);
    assert!(
        checked.diagnostics.is_empty(),
        "faro_check diagnostics for {label}: {:#?}",
        checked.diagnostics
    );
    let mir = lower_workspace(&checked)
        .unwrap_or_else(|err| panic!("lower_workspace failed for {label}: {err}"));

    let mut interp = Interpreter::new(mir.clone(), RuntimeConfig::default());
    let report = interp.run_tests(None);
    assert!(
        report.ok && report.passed >= min_passed && report.failed == 0,
        "faro-mir @test suite failed for {label} (expected >= {min_passed} passed, 0 failed): {report:#?}"
    );

    let opts = CodegenOptions {
        emit_main: false,
        emit_tests: true,
        check_leaks: true,
        contract_mode: ContractMode::All,
        test_filter: None,
        freestanding: false,
        ..Default::default()
    };
    let (c_src, out) = compile_and_run_c11_pedantic(label, &mir, &opts);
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
fn diff_vec_index_mut_cow_and_rc() {
    let src = r#"
pub struct Boxed {
    pub tag: String,
    pub val: i64,
}

fn dyn_str(prefix: str, n: i64) -> String {
    return String.concat([prefix, "-", n.to_string().as_str()])
}

@test
pub fn test_vec_index_assign_rc_and_cow() uses [Alloc] {
    let mut v: Vec<String> = Vec.new()
    v.push(dyn_str("a", 1))
    v.push(dyn_str("b", 2))
    let v_shared: Vec<String> = v.copy()

    v[0] = dyn_str("updated", 9)
    assert(v[0] == "updated-9")
    assert(v[1] == "b-2")
    assert(v_shared[0] == "a-1")
    assert(v_shared[1] == "b-2")

    let mut boxes: Vec<Boxed> = Vec.new()
    boxes.push(Boxed(tag: dyn_str("t", 1), val: 10))
    boxes[0].tag = dyn_str("t", 2)
    boxes[0].val = 20
    assert(boxes[0].tag == "t-2")
    assert(boxes[0].val == 20)
}
"#;
    let mir = lower_faro_src("vec_index_mut_cow_rc", src);
    let mut interp = Interpreter::new(mir.clone(), RuntimeConfig::default());
    let report = interp.run_tests(None);
    assert!(
        report.ok && report.passed == 1 && report.failed == 0,
        "faro-mir failed: {report:#?}"
    );
    let (c_src, out) = compile_and_run_c11_pedantic(
        "vec_index_mut_cow_rc",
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
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "vec_index_mut_cow_rc failed (status {:?}):\nstderr: {}\nC:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr),
        c_src
    );
}

#[test]
fn diff_corpus_spec_examples_view_lexer_and_verify_find() {
    let root = repo_root();

    let lexer_path = "spec/examples/valid/02_view_lexer.faro";
    let lexer_src = fs::read_to_string(root.join(lexer_path))
        .unwrap_or_else(|e| panic!("failed reading {lexer_path}: {e}"));
    let lexer_test_src = r#"
@test
fn test_view_lexer_tokens_and_eof() {
    let mut lx = Lexer.new("  hello   world  faro ")
    match lx.next() {
        Some(w) => assert(w.text.eq("hello")),
        None => assert(false),
    }
    match lx.next() {
        Some(w) => assert(w.text.eq("world")),
        None => assert(false),
    }
    match lx.next() {
        Some(w) => assert(w.text.eq("faro")),
        None => assert(false),
    }
    assert(lx.next() == None)
    assert(lx.next() == None)

    let mut empty_lx = Lexer.new("")
    assert(empty_lx.next() == None)

    let mut ws_lx = Lexer.new("    ")
    assert(ws_lx.next() == None)

    let mut single_lx = Lexer.new("token")
    match single_lx.next() {
        Some(w) => assert(w.text.eq("token")),
        None => assert(false),
    }
    assert(single_lx.next() == None)
}
"#;
    assert_workspace_differential_tests_pass(
        "spec_02_view_lexer",
        &[
            SourceFile {
                name: lexer_path.to_string(),
                content: lexer_src,
            },
            SourceFile {
                name: "02_view_lexer_test.faro".to_string(),
                content: lexer_test_src.to_string(),
            },
        ],
        1,
    );

    let find_path = "spec/examples/valid/09_verify_find.faro";
    let find_src = fs::read_to_string(root.join(find_path))
        .unwrap_or_else(|e| panic!("failed reading {find_path}: {e}"));
    let find_test_src = r#"
@test
fn test_verify_find_found_missing_and_empty() {
    let empty: Vec<u32> = Vec.new()
    assert(find(empty.as_slice(), 0) == None)
    assert(find(empty.as_slice(), 42) == None)

    let mut single: Vec<u32> = Vec.new()
    single.push(42)
    assert(find(single.as_slice(), 42) == Some(0))
    assert(find(single.as_slice(), 7) == None)

    let mut xs: Vec<u32> = Vec.new()
    xs.push(10)
    xs.push(20)
    xs.push(30)
    xs.push(20)
    xs.push(40)
    let s = xs.as_slice()
    assert(find(s, 10) == Some(0))
    assert(find(s, 20) == Some(1))
    assert(find(s, 30) == Some(2))
    assert(find(s, 40) == Some(4))
    assert(find(s, 99) == None)
}
"#;
    assert_workspace_differential_tests_pass(
        "spec_09_verify_find",
        &[
            SourceFile {
                name: find_path.to_string(),
                content: find_src,
            },
            SourceFile {
                name: "09_verify_find_test.faro".to_string(),
                content: find_test_src.to_string(),
            },
        ],
        1,
    );
}

#[test]
fn diff_corpus_phase0b_all_eight_algorithms() {
    let root = repo_root();
    let ref_dir = root.join("bench/phase0b/references/faro");
    let mut algo_ids: Vec<String> = fs::read_dir(&ref_dir)
        .unwrap_or_else(|e| panic!("failed reading {}: {e}", ref_dir.display()))
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("a0") && name.ends_with(".faro") {
                Some(name.trim_end_matches(".faro").to_string())
            } else {
                None
            }
        })
        .collect();
    algo_ids.sort();
    assert_eq!(
        algo_ids.len(),
        8,
        "expected 8 Phase 0b algorithm references in {}, found {:?}",
        ref_dir.display(),
        algo_ids
    );

    for id in &algo_ids {
        let ref_rel = format!("bench/phase0b/references/faro/{id}.faro");
        let test_rel = format!("bench/phase0b/tests/{id}_test.faro");
        let ref_src = fs::read_to_string(root.join(&ref_rel))
            .unwrap_or_else(|e| panic!("failed reading {ref_rel}: {e}"));
        let test_src = fs::read_to_string(root.join(&test_rel))
            .unwrap_or_else(|e| panic!("failed reading {test_rel}: {e}"));

        assert_workspace_differential_tests_pass(
            id,
            &[
                SourceFile {
                    name: ref_rel,
                    content: ref_src,
                },
                SourceFile {
                    name: test_rel,
                    content: test_src,
                },
            ],
            2,
        );
    }
}

#[test]
fn diff_vec_drop_place_cow_detach_shared_static() {
    let sp = Span::new("vec_cow_static.faro", 0, 1);
    let vec_str_ty = Ty::Named {
        name: "Vec".into(),
        args: vec![Ty::Prim(PrimTy::String)],
    };
    let slice_str_ty = Ty::Named {
        name: "Slice".into(),
        args: vec![Ty::Prim(PrimTy::String)],
    };
    let mut prog = MirProgram::new();

    // __static_S_VEC() -> [String.concat(["init", "-0"]), String.concat(["keep", "-1"])]
    let mut init_fn = MirFn::new(
        "__static_S_VEC",
        "vec_cow_static.faro",
        vec_str_ty.clone(),
        sp.clone(),
    );
    let sl0 = init_fn.alloc_local(None, slice_str_ty.clone(), false, false);
    let sl1 = init_fn.alloc_local(None, slice_str_ty.clone(), false, false);
    let s0 = init_fn.alloc_local(None, Ty::Prim(PrimTy::String), false, false);
    let s1 = init_fn.alloc_local(None, Ty::Prim(PrimTy::String), false, false);
    let out_v = init_fn.alloc_local(None, vec_str_ty.clone(), false, false);
    let ib0 = init_fn.entry_block();
    let ib1 = init_fn.alloc_block();
    let ib2 = init_fn.alloc_block();
    init_fn.push_stmt(
        ib0,
        MirStmt::Assign(
            Place::local(sl0),
            Rvalue::Array(vec![
                Operand::Const(MirConst::Str("init".into())),
                Operand::Const(MirConst::Str("-0".into())),
            ]),
        ),
    );
    init_fn.set_terminator(
        ib0,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "String".into(),
                method: "concat".into(),
            },
            args: vec![MirArg {
                operand: Operand::Move(Place::local(sl0)),
                inout_place: None,
            }],
            dst: Place::local(s0),
            next_bb: ib1,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    init_fn.push_stmt(
        ib1,
        MirStmt::Assign(
            Place::local(sl1),
            Rvalue::Array(vec![
                Operand::Const(MirConst::Str("keep".into())),
                Operand::Const(MirConst::Str("-1".into())),
            ]),
        ),
    );
    init_fn.set_terminator(
        ib1,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "String".into(),
                method: "concat".into(),
            },
            args: vec![MirArg {
                operand: Operand::Move(Place::local(sl1)),
                inout_place: None,
            }],
            dst: Place::local(s1),
            next_bb: ib2,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    init_fn.push_stmt(
        ib2,
        MirStmt::Assign(
            Place::local(out_v),
            Rvalue::Array(vec![
                Operand::Move(Place::local(s0)),
                Operand::Move(Place::local(s1)),
            ]),
        ),
    );
    init_fn.set_terminator(ib2, Terminator::Return(Operand::Move(Place::local(out_v))));
    let init_id = prog.alloc_fn(init_fn);
    prog.statics.push(MirStaticDef {
        name: "S_VEC".into(),
        is_mut: true,
        ty: vec_str_ty.clone(),
        init_fn: init_id,
    });

    // main():
    //   let mut v = ReadStatic("S_VEC")     // rc == 2!
    //   let new_s = String.concat(["updated", "-9"])
    //   v[0] = new_s                        // DropPlace(v[0]) must CoW-detach v BEFORE dropping!
    //   let s_after = ReadStatic("S_VEC")
    //   assert(v[0] == "updated-9")
    //   assert(v[1] == "keep-1")
    //   assert(s_after[0] == "init-0")
    //   assert(s_after[1] == "keep-1")
    let mut main_fn = MirFn::new(
        "main",
        "vec_cow_static.faro",
        Ty::Prim(PrimTy::Unit),
        sp.clone(),
    );
    let v = main_fn.alloc_local(Some("v".into()), vec_str_ty.clone(), true, false);
    let sl_new = main_fn.alloc_local(None, slice_str_ty, false, false);
    let new_s = main_fn.alloc_local(None, Ty::Prim(PrimTy::String), false, false);
    let s_after = main_fn.alloc_local(Some("s_after".into()), vec_str_ty, false, false);
    let eq0 = main_fn.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let eq1 = main_fn.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let eq2 = main_fn.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let eq3 = main_fn.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let u = main_fn.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);

    let mb0 = main_fn.entry_block();
    let mb1 = main_fn.alloc_block();
    let mb2 = main_fn.alloc_block();
    let mb3 = main_fn.alloc_block();
    let mb4 = main_fn.alloc_block();
    let mb5 = main_fn.alloc_block();

    main_fn.push_stmt(
        mb0,
        MirStmt::Assign(Place::local(v), Rvalue::ReadStatic("S_VEC".into())),
    );
    main_fn.push_stmt(
        mb0,
        MirStmt::Assign(
            Place::local(sl_new),
            Rvalue::Array(vec![
                Operand::Const(MirConst::Str("updated".into())),
                Operand::Const(MirConst::Str("-9".into())),
            ]),
        ),
    );
    main_fn.set_terminator(
        mb0,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "String".into(),
                method: "concat".into(),
            },
            args: vec![MirArg {
                operand: Operand::Move(Place::local(sl_new)),
                inout_place: None,
            }],
            dst: Place::local(new_s),
            next_bb: mb1,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    let idx0 = Projection::Index(Operand::Const(MirConst::Int(0, Ty::Prim(PrimTy::Usize))));
    let idx1 = Projection::Index(Operand::Const(MirConst::Int(1, Ty::Prim(PrimTy::Usize))));
    main_fn.push_stmt(
        mb1,
        MirStmt::Assign(
            Place::local(v).with_projection(idx0.clone()),
            Rvalue::Use(Operand::Move(Place::local(new_s))),
        ),
    );
    main_fn.push_stmt(
        mb1,
        MirStmt::Assign(Place::local(s_after), Rvalue::ReadStatic("S_VEC".into())),
    );
    main_fn.push_stmt(
        mb1,
        MirStmt::Assign(
            Place::local(eq0),
            Rvalue::Binary(
                BinaryOp::Eq,
                Operand::Copy(Place::local(v).with_projection(idx0.clone())),
                Operand::Const(MirConst::Str("updated-9".into())),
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
                operand: Operand::Copy(Place::local(eq0)),
                inout_place: None,
            }],
            dst: Place::local(u),
            next_bb: mb2,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    main_fn.push_stmt(
        mb2,
        MirStmt::Assign(
            Place::local(eq1),
            Rvalue::Binary(
                BinaryOp::Eq,
                Operand::Copy(Place::local(v).with_projection(idx1.clone())),
                Operand::Const(MirConst::Str("keep-1".into())),
            ),
        ),
    );
    main_fn.set_terminator(
        mb2,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "assert".into(),
            },
            args: vec![MirArg {
                operand: Operand::Copy(Place::local(eq1)),
                inout_place: None,
            }],
            dst: Place::local(u),
            next_bb: mb3,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    main_fn.push_stmt(
        mb3,
        MirStmt::Assign(
            Place::local(eq2),
            Rvalue::Binary(
                BinaryOp::Eq,
                Operand::Copy(Place::local(s_after).with_projection(idx0)),
                Operand::Const(MirConst::Str("init-0".into())),
            ),
        ),
    );
    main_fn.set_terminator(
        mb3,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "assert".into(),
            },
            args: vec![MirArg {
                operand: Operand::Copy(Place::local(eq2)),
                inout_place: None,
            }],
            dst: Place::local(u),
            next_bb: mb4,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );

    main_fn.push_stmt(
        mb4,
        MirStmt::Assign(
            Place::local(eq3),
            Rvalue::Binary(
                BinaryOp::Eq,
                Operand::Copy(Place::local(s_after).with_projection(idx1)),
                Operand::Const(MirConst::Str("keep-1".into())),
            ),
        ),
    );
    main_fn.set_terminator(
        mb4,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "assert".into(),
            },
            args: vec![MirArg {
                operand: Operand::Copy(Place::local(eq3)),
                inout_place: None,
            }],
            dst: Place::local(u),
            next_bb: mb5,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    main_fn.set_terminator(mb5, Terminator::Return(Operand::Const(MirConst::Unit)));

    let main_id = prog.alloc_fn(main_fn);
    prog.entry_main = Some(main_id);

    let mut interp = Interpreter::new(prog.clone(), RuntimeConfig::default());
    assert!(matches!(
        interp.run_main().expect("faro-mir run_main"),
        faro_mir::EvalOutcome::Return(_)
    ));

    let (c_src, out) = compile_and_run_c11_pedantic(
        "vec_drop_place_cow_shared",
        &prog,
        &CodegenOptions {
            emit_main: true,
            emit_tests: false,
            check_leaks: true,
            contract_mode: ContractMode::All,
            test_filter: None,
            freestanding: false,
            ..Default::default()
        },
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "vec_drop_place_cow_shared failed (status {:?}):\nstderr: {}\nC:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr),
        c_src
    );
    let _ = BlockId(0);
}

#[test]
fn diff_recursive_tree_structural_eq_pedantic_and_zero_leaks() {
    let src = r#"
pub struct Tree {
    pub val: i64,
    pub children: Vec<Tree>,
}

fn leaf(v: i64) -> Tree {
    return Tree(val: v, children: Vec.new())
}

fn node(v: i64, take c1: Tree, take c2: Tree) -> Tree {
    let mut cs: Vec<Tree> = Vec.new()
    cs.push(c1)
    cs.push(c2)
    return Tree(val: v, children: cs)
}

@test
pub fn test_recursive_tree_structural_eq() uses [Alloc] {
    let t1: Tree = node(1, leaf(2), node(3, leaf(4), leaf(5)))
    let t2: Tree = node(1, leaf(2), node(3, leaf(4), leaf(5)))
    let t3: Tree = node(1, leaf(2), node(3, leaf(4), leaf(99)))
    let t4: Tree = node(1, leaf(2), leaf(3))
    assert(t1 == t2)
    assert(!(t1 != t2))
    assert(t1 != t3)
    assert(!(t1 == t3))
    assert(t1 != t4)
}
"#;
    let mir = lower_faro_src("recursive_tree_eq", src);
    let mut interp = Interpreter::new(mir.clone(), RuntimeConfig::default());
    let report = interp.run_tests(None);
    assert!(
        report.ok && report.passed == 1 && report.failed == 0,
        "faro-mir failed: {report:#?}"
    );
    let (c_src, out) = compile_and_run_c11_pedantic(
        "recursive_tree_eq",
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
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "recursive_tree_eq failed (status {:?}):\nstderr: {}\nC:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr),
        c_src
    );
    assert!(
        c_src.contains("faro_eq_Tree(") && c_src.contains("faro_eq_vec_Tree("),
        "expected recursive faro_eq_Tree and faro_eq_vec_Tree helpers:\n{c_src}"
    );
}

#[test]
fn diff_projected_assign_call_ordering_and_slice_sbuf_loop_overwrite() {
    let src = r#"
pub enum FailErr {
    Boom(String),
}

pub struct Node {
    pub tag: String,
    pub children: Vec<Node>,
}

fn dyn_str(prefix: str, n: i64) -> String {
    return String.concat([prefix, "-", n.to_string().as_str()])
}

fn maybe_label(should_fail: bool, n: i64) -> String ! FailErr {
    if should_fail {
        fail FailErr.Boom(dyn_str("err", n))
    }
    return dyn_str("ok", n)
}

pub fn make_child_node(take v: Vec<Node>, take label: String) -> Node uses [Alloc] {
    return Node(tag: label, children: v)
}

fn try_overwrite_elem(should_fail: bool) -> String ! FailErr {
    let mut v: Vec<String> = Vec.new()
    v.push(dyn_str("init", 1))
    v[0] = maybe_label(should_fail, 2)?
    return v[0]
}

@test
pub fn test_projected_eval_order_fallible_and_sbuf_loop() uses [Alloc] {
    // 1. Fallible call into v[0] with auto-propagation.
    match try_overwrite_elem(true) {
        Ok(_s) => assert(false),
        Err(e) => match e {
            FailErr.Boom(msg) => assert(msg == "err-2"),
        },
    }
    match try_overwrite_elem(false) {
        Ok(s) => assert(s == "ok-2"),
        Err(_e) => assert(false),
    }

    // 2. Projected call/assign where RHS consumes duped/copied base `outer`.
    let mut nodes: Vec<Node> = Vec.new()
    nodes.push(Node(tag: dyn_str("leaf", 0), children: Vec.new()))
    let mut outer: Vec<Node> = Vec.new()
    outer.push(Node(tag: dyn_str("slot", 0), children: Vec.new()))
    outer[0] = make_child_node(nodes, dyn_str("parent", 1))
    assert(outer[0].tag == "parent-1")
    assert(outer[0].children[0].tag == "leaf-0")

    // 3. Loop overwriting Slice<String> sbuf using element read from previous iteration.
    let mut i: i64 = 1
    let mut acc: String = dyn_str("start", 0)
    while i <= 3 {
        let cur: String = acc
        let step: String = dyn_str("step", i)
        let parts: Slice<String> = [cur, step]
        let next: String = String.concat([parts[0].as_str(), ":", parts[1].as_str()])
        acc = next
        i = i + 1
    }
    assert(acc == "start-0:step-1:step-2:step-3")
}
"#;
    let mir = lower_faro_src("proj_call_order_and_sbuf", src);
    let mut interp = Interpreter::new(mir.clone(), RuntimeConfig::default());
    let report = interp.run_tests(None);
    assert!(
        report.ok && report.passed == 1 && report.failed == 0,
        "faro-mir failed: {report:#?}"
    );
    let (c_src, out) = compile_and_run_c11_pedantic(
        "proj_call_order_and_sbuf",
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
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "proj_call_order_and_sbuf failed (status {:?}):\nstderr: {}\nC:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr),
        c_src
    );

    // 4. MIR-level test: projected fallible Terminator::Call into `v[0]` with `DropOldPlace(v[0])`
    //    for both `unwind_fail_bb: Some(fb)` and `unwind_fail_bb: None` (auto-propagate).
    //    When the callee fails, `v[0]` must NOT be double-dropped!
    let sp = Span::new("proj_fallible_call.faro", 0, 1);
    let vec_str_ty = Ty::Named {
        name: "Vec".into(),
        args: vec![Ty::Prim(PrimTy::String)],
    };
    let slice_str_ty = Ty::Named {
        name: "Slice".into(),
        args: vec![Ty::Prim(PrimTy::String)],
    };
    let err_ty = Ty::Named {
        name: "FailErr".into(),
        args: Vec::new(),
    };
    let res_str_ty = Ty::Named {
        name: "Result".into(),
        args: vec![Ty::Prim(PrimTy::String), err_ty.clone()],
    };
    let mut mprog = MirProgram::new();
    mprog.enums.insert("FailErr".into(), vec!["Boom".into()]);
    mprog
        .enum_payloads
        .entry("FailErr".into())
        .or_default()
        .insert("Boom".into(), vec![Ty::Prim(PrimTy::String)]);

    // fallible_from_vec(v: Vec<String>, should_fail: bool) -> String ! FailErr
    let mut cal = MirFn::new(
        "fallible_from_vec",
        "proj_fallible_call.faro",
        Ty::Prim(PrimTy::String),
        sp.clone(),
    );
    cal.is_fallible = true;
    let cp_v = cal.alloc_local(Some("v".into()), vec_str_ty.clone(), false, false);
    let cp_f = cal.alloc_local(Some("fail".into()), Ty::Prim(PrimTy::Bool), false, false);
    cal.params.push(MirParam {
        local: cp_v,
        name: "v".into(),
        mode: ParamMode::Borrow,
        ty: vec_str_ty.clone(),
    });
    cal.params.push(MirParam {
        local: cp_f,
        name: "fail".into(),
        mode: ParamMode::Borrow,
        ty: Ty::Prim(PrimTy::Bool),
    });
    let cs_err = cal.alloc_local(None, Ty::Prim(PrimTy::String), false, false);
    let csl_err = cal.alloc_local(None, slice_str_ty.clone(), false, false);
    let cs_ok = cal.alloc_local(None, Ty::Prim(PrimTy::String), false, false);
    let csl_ok = cal.alloc_local(None, slice_str_ty.clone(), false, false);
    let ce_val = cal.alloc_local(None, err_ty.clone(), false, false);
    let cb_fail = cal.alloc_block();
    let cb_fail2 = cal.alloc_block();
    let cb_ok = cal.alloc_block();
    let cb_ok2 = cal.alloc_block();
    cal.set_terminator(
        BlockId(0),
        Terminator::Branch {
            cond: Operand::Copy(Place::local(cp_f)),
            then_bb: cb_fail,
            else_bb: cb_ok,
        },
    );
    cal.push_stmt(
        cb_fail,
        MirStmt::Assign(
            Place::local(csl_err),
            Rvalue::Array(vec![
                Operand::Const(MirConst::Str("fail".into())),
                Operand::Const(MirConst::Str("-msg".into())),
            ]),
        ),
    );
    cal.set_terminator(
        cb_fail,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "String".into(),
                method: "concat".into(),
            },
            args: vec![MirArg {
                operand: Operand::Move(Place::local(csl_err)),
                inout_place: None,
            }],
            dst: Place::local(cs_err),
            next_bb: cb_fail2,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    cal.push_stmt(
        cb_fail2,
        MirStmt::Assign(
            Place::local(ce_val),
            Rvalue::Enum {
                enum_name: "FailErr".into(),
                variant: "Boom".into(),
                fields: vec![Operand::Move(Place::local(cs_err))],
            },
        ),
    );
    cal.set_terminator(
        cb_fail2,
        Terminator::Fail(Operand::Move(Place::local(ce_val))),
    );
    cal.push_stmt(
        cb_ok,
        MirStmt::Assign(
            Place::local(csl_ok),
            Rvalue::Array(vec![
                Operand::Const(MirConst::Str("ok".into())),
                Operand::Const(MirConst::Str("-msg".into())),
            ]),
        ),
    );
    cal.set_terminator(
        cb_ok,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "String".into(),
                method: "concat".into(),
            },
            args: vec![MirArg {
                operand: Operand::Move(Place::local(csl_ok)),
                inout_place: None,
            }],
            dst: Place::local(cs_ok),
            next_bb: cb_ok2,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    cal.set_terminator(
        cb_ok2,
        Terminator::Return(Operand::Move(Place::local(cs_ok))),
    );
    let cal_id = mprog.alloc_fn(cal);

    // auto_prop(should_fail: bool) -> String ! FailErr:
    //   v = [String.concat(["init", "-0"])]
    //   v[0] = fallible_from_vec(v, should_fail)  (unwind_fail_bb: None)
    //   return v[0]
    let mut prop_fn = MirFn::new(
        "auto_prop",
        "proj_fallible_call.faro",
        Ty::Prim(PrimTy::String),
        sp.clone(),
    );
    prop_fn.is_fallible = true;
    let pp_f = prop_fn.alloc_local(Some("fail".into()), Ty::Prim(PrimTy::Bool), false, false);
    prop_fn.params.push(MirParam {
        local: pp_f,
        name: "fail".into(),
        mode: ParamMode::Borrow,
        ty: Ty::Prim(PrimTy::Bool),
    });
    let pv = prop_fn.alloc_local(Some("v".into()), vec_str_ty.clone(), true, false);
    let psl = prop_fn.alloc_local(None, slice_str_ty.clone(), false, false);
    let ps0 = prop_fn.alloc_local(None, Ty::Prim(PrimTy::String), false, false);
    let pb1 = prop_fn.alloc_block();
    let pb2 = prop_fn.alloc_block();
    prop_fn.push_stmt(
        BlockId(0),
        MirStmt::Assign(
            Place::local(psl),
            Rvalue::Array(vec![
                Operand::Const(MirConst::Str("init".into())),
                Operand::Const(MirConst::Str("-0".into())),
            ]),
        ),
    );
    prop_fn.set_terminator(
        BlockId(0),
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "String".into(),
                method: "concat".into(),
            },
            args: vec![MirArg {
                operand: Operand::Move(Place::local(psl)),
                inout_place: None,
            }],
            dst: Place::local(ps0),
            next_bb: pb1,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    let idx0 = Projection::Index(Operand::Const(MirConst::Int(0, Ty::Prim(PrimTy::Usize))));
    prop_fn.push_stmt(
        pb1,
        MirStmt::Assign(
            Place::local(pv),
            Rvalue::Array(vec![Operand::Move(Place::local(ps0))]),
        ),
    );
    prop_fn.set_terminator(
        pb1,
        Terminator::Call {
            callee: MirCallee::Fn(cal_id),
            args: vec![
                MirArg {
                    operand: Operand::Copy(Place::local(pv)),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Copy(Place::local(pp_f)),
                    inout_place: None,
                },
            ],
            dst: Place::local(pv).with_projection(idx0.clone()),
            next_bb: pb2,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    prop_fn.set_terminator(
        pb2,
        Terminator::Return(Operand::Copy(
            Place::local(pv).with_projection(idx0.clone()),
        )),
    );
    let prop_id = mprog.alloc_fn(prop_fn);

    let _ = res_str_ty;
    // main():
    //   1) auto_prop(true) -> unwind_fail_bb: Some(mb_got_err)
    //   2) auto_prop(false) -> next_bb: mb_got_ok
    let mut main_fn = MirFn::new(
        "main",
        "proj_fallible_call.faro",
        Ty::Prim(PrimTy::Unit),
        sp.clone(),
    );
    let m_fail_dst = main_fn.alloc_local(None, Ty::Prim(PrimTy::String), false, false);
    let m_ok_dst = main_fn.alloc_local(None, Ty::Prim(PrimTy::String), false, false);
    let m_eq_ok = main_fn.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let mu = main_fn.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);

    let mb_unreach_ok = main_fn.alloc_block();
    let mb_got_err = main_fn.alloc_block();
    let mb_got_ok = main_fn.alloc_block();
    let mb_unreach_fail = main_fn.alloc_block();
    let mb_ret = main_fn.alloc_block();

    main_fn.set_terminator(
        BlockId(0),
        Terminator::Call {
            callee: MirCallee::Fn(prop_id),
            args: vec![MirArg {
                operand: Operand::Const(MirConst::Bool(true)),
                inout_place: None,
            }],
            dst: Place::local(m_fail_dst),
            next_bb: mb_unreach_ok,
            unwind_fail_bb: Some(mb_got_err),
            span: sp.clone(),
        },
    );
    main_fn.set_terminator(mb_unreach_ok, Terminator::Unreachable);

    main_fn.set_terminator(
        mb_got_err,
        Terminator::Call {
            callee: MirCallee::Fn(prop_id),
            args: vec![MirArg {
                operand: Operand::Const(MirConst::Bool(false)),
                inout_place: None,
            }],
            dst: Place::local(m_ok_dst),
            next_bb: mb_got_ok,
            unwind_fail_bb: Some(mb_unreach_fail),
            span: sp.clone(),
        },
    );
    main_fn.set_terminator(mb_unreach_fail, Terminator::Unreachable);

    main_fn.push_stmt(
        mb_got_ok,
        MirStmt::Assign(
            Place::local(m_eq_ok),
            Rvalue::Binary(
                BinaryOp::Eq,
                Operand::Copy(Place::local(m_ok_dst)),
                Operand::Const(MirConst::Str("ok-msg".into())),
            ),
        ),
    );
    main_fn.set_terminator(
        mb_got_ok,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "assert".into(),
            },
            args: vec![MirArg {
                operand: Operand::Copy(Place::local(m_eq_ok)),
                inout_place: None,
            }],
            dst: Place::local(mu),
            next_bb: mb_ret,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    main_fn.set_terminator(mb_ret, Terminator::Return(Operand::Const(MirConst::Unit)));
    let m_id = mprog.alloc_fn(main_fn);
    mprog.entry_main = Some(m_id);

    let mut minterp = Interpreter::new(mprog.clone(), RuntimeConfig::default());
    assert!(matches!(
        minterp.run_main().expect("faro-mir run_main"),
        faro_mir::EvalOutcome::Return(_)
    ));
    let (mc_src, mout) = compile_and_run_c11_pedantic(
        "proj_fallible_call",
        &mprog,
        &CodegenOptions {
            emit_main: true,
            emit_tests: false,
            check_leaks: true,
            contract_mode: ContractMode::All,
            test_filter: None,
            freestanding: false,
            ..Default::default()
        },
    );
    assert_eq!(
        mout.status.code(),
        Some(0),
        "proj_fallible_call failed (status {:?}):\nstderr: {}\nC:\n{}",
        mout.status.code(),
        String::from_utf8_lossy(&mout.stderr),
        mc_src
    );

    // 5. C11 verification for projected fallible Terminator::Call with `unwind_fail_bb: Some(fb)`:
    //    `v[0]` is NOT overwritten on fail, so `saved_olds` (`DropOldPlace(v[0])`) must NOT be dropped on fail.
    let mut unwind_prog = MirProgram::new();
    unwind_prog.enums = mprog.enums.clone();
    unwind_prog.enum_payloads = mprog.enum_payloads.clone();
    let cal_id2 = unwind_prog.alloc_fn(mprog.get_fn(cal_id).unwrap().clone());
    let mut umain = MirFn::new(
        "main",
        "proj_fallible_call.faro",
        Ty::Prim(PrimTy::Unit),
        sp.clone(),
    );
    let uv = umain.alloc_local(Some("v".into()), vec_str_ty, true, false);
    let usl = umain.alloc_local(None, slice_str_ty, false, false);
    let us0 = umain.alloc_local(None, Ty::Prim(PrimTy::String), false, false);
    let ueq = umain.alloc_local(None, Ty::Prim(PrimTy::Bool), false, false);
    let uu = umain.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
    let ub1 = umain.alloc_block();
    let ub_ok = umain.alloc_block();
    let ub_fail = umain.alloc_block();
    let ub_ret = umain.alloc_block();

    umain.push_stmt(
        BlockId(0),
        MirStmt::Assign(
            Place::local(usl),
            Rvalue::Array(vec![
                Operand::Const(MirConst::Str("keep".into())),
                Operand::Const(MirConst::Str("-0".into())),
            ]),
        ),
    );
    umain.set_terminator(
        BlockId(0),
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "String".into(),
                method: "concat".into(),
            },
            args: vec![MirArg {
                operand: Operand::Move(Place::local(usl)),
                inout_place: None,
            }],
            dst: Place::local(us0),
            next_bb: ub1,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    umain.push_stmt(
        ub1,
        MirStmt::Assign(
            Place::local(uv),
            Rvalue::Array(vec![Operand::Move(Place::local(us0))]),
        ),
    );
    umain.set_terminator(
        ub1,
        Terminator::Call {
            callee: MirCallee::Fn(cal_id2),
            args: vec![
                MirArg {
                    operand: Operand::Copy(Place::local(uv)),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Const(MirConst::Bool(true)),
                    inout_place: None,
                },
            ],
            dst: Place::local(uv).with_projection(idx0.clone()),
            next_bb: ub_ok,
            unwind_fail_bb: Some(ub_fail),
            span: sp.clone(),
        },
    );
    umain.set_terminator(
        ub_ok,
        Terminator::Trap {
            kind: "assert".into(),
            message: "expected fail".into(),
            span: sp.clone(),
        },
    );
    umain.push_stmt(
        ub_fail,
        MirStmt::Assign(
            Place::local(ueq),
            Rvalue::Binary(
                BinaryOp::Eq,
                Operand::Copy(Place::local(uv).with_projection(idx0)),
                Operand::Const(MirConst::Str("keep-0".into())),
            ),
        ),
    );
    umain.set_terminator(
        ub_fail,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: String::new(),
                method: "assert".into(),
            },
            args: vec![MirArg {
                operand: Operand::Copy(Place::local(ueq)),
                inout_place: None,
            }],
            dst: Place::local(uu),
            next_bb: ub_ret,
            unwind_fail_bb: None,
            span: sp,
        },
    );
    umain.set_terminator(ub_ret, Terminator::Return(Operand::Const(MirConst::Unit)));
    let um_id = unwind_prog.alloc_fn(umain);
    unwind_prog.entry_main = Some(um_id);

    let (uc_src, uout) = compile_and_run_c11_pedantic(
        "proj_fallible_unwind",
        &unwind_prog,
        &CodegenOptions {
            emit_main: true,
            emit_tests: false,
            check_leaks: true,
            contract_mode: ContractMode::All,
            test_filter: None,
            freestanding: false,
            ..Default::default()
        },
    );
    assert_eq!(
        uout.status.code(),
        Some(0),
        "proj_fallible_unwind failed (status {:?}):\nstderr: {}\nC:\n{}",
        uout.status.code(),
        String::from_utf8_lossy(&uout.stderr),
        uc_src
    );
}

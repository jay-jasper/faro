use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use faro_c11::{
    compile_c11_freestanding_obj, emit_c11, write_freestanding_runtime_header, CcConfig,
    CodegenOptions,
};
use faro_check::{check_workspace_detailed, SourceFile};
use faro_mir::{lower_workspace, ContractMode, MirProgram};
use faro_syntax::ast::ParamMode;
use faro_types::ty::{PrimTy, Ty};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempTestDir {
    path: PathBuf,
}

impl TempTestDir {
    fn new(label: &str) -> Self {
        let pid = std::process::id();
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("faro_c11_bm_{label}_{pid}_{seq}"));
        fs::create_dir_all(&path).expect("create unique temp test dir");
        Self { path }
    }
}

impl Drop for TempTestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn lower_faro(name: &str, src: &str) -> MirProgram {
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
fn mir_preserves_systems_metadata_for_05_and_06_examples() {
    let src_05 = include_str!("../../../spec/examples/valid/05_systems_static_ffi.faro");
    let prog_05 = lower_faro("05_systems_static_ffi.faro", src_05);

    assert_eq!(prog_05.extern_fns.len(), 1);
    let ext = &prog_05.extern_fns[0];
    assert_eq!(ext.name, "memcmp");
    assert_eq!(ext.abi, "C");
    assert_eq!(
        ext.params,
        vec![
            (
                "a".to_string(),
                ParamMode::Borrow,
                Ty::Named {
                    name: "Ptr".to_string(),
                    args: vec![Ty::Prim(PrimTy::U8)],
                },
            ),
            (
                "b".to_string(),
                ParamMode::Borrow,
                Ty::Named {
                    name: "Ptr".to_string(),
                    args: vec![Ty::Prim(PrimTy::U8)],
                },
            ),
            ("n".to_string(), ParamMode::Borrow, Ty::Prim(PrimTy::Usize)),
        ]
    );
    assert_eq!(ext.ret_ty, Ty::Prim(PrimTy::I32));

    let debit_id = prog_05
        .pub_fn_by_name
        .get("faro_ledger_debit")
        .copied()
        .expect("faro_ledger_debit fn");
    let debit_fn = prog_05.get_fn(debit_id).expect("faro_ledger_debit MirFn");
    assert_eq!(debit_fn.export_abi.as_deref(), Some("C"));
    assert_eq!(debit_fn.section, None);
    assert!(!debit_fn.is_interrupt);
    assert!(!debit_fn.is_panic_handler);

    let isr_id = prog_05
        .pub_fn_by_name
        .get("timer_isr")
        .copied()
        .expect("timer_isr fn");
    let isr_fn = prog_05.get_fn(isr_id).expect("timer_isr MirFn");
    assert!(isr_fn.is_interrupt);
    assert!(!isr_fn.is_panic_handler);

    let panic_id = prog_05
        .pub_fn_by_name
        .get("on_panic")
        .copied()
        .expect("on_panic fn");
    let panic_fn = prog_05.get_fn(panic_id).expect("on_panic MirFn");
    assert!(panic_fn.is_panic_handler);
    assert_eq!(prog_05.panic_handler, Some(panic_id));

    let src_06 = include_str!("../../../spec/examples/valid/06_kernel_uart.faro");
    let prog_06 = lower_faro("06_kernel_uart.faro", src_06);

    let kmain_id = prog_06
        .pub_fn_by_name
        .get("kmain")
        .copied()
        .expect("kmain fn");
    let kmain_fn = prog_06.get_fn(kmain_id).expect("kmain MirFn");
    assert_eq!(kmain_fn.export_abi.as_deref(), Some("C"));
    assert_eq!(kmain_fn.section.as_deref(), Some(".text.boot"));

    let regs = prog_06
        .structs
        .get("Ns16550Regs")
        .expect("Ns16550Regs struct");
    assert!(regs.is_repr_c);
    assert!(!regs.is_packed);
    assert_eq!(regs.align, None);

    assert_eq!(prog_06.comptime_asserts.len(), 1);
    let ca = &prog_06.comptime_asserts[0];
    assert_eq!(ca.type_name, "Ns16550Regs");
    assert!(!ca.is_align);
    assert_eq!(ca.expected, 6);

    let layout_src = r#"
@repr(C)
@packed
@align(16)
pub struct AlignedHdr {
    tag: u8,
    val: u64,
}

comptime { assert(align_of(AlignedHdr) == 16) }
"#;
    let layout_prog = lower_faro("layout_attrs.faro", layout_src);
    let hdr = layout_prog
        .structs
        .get("AlignedHdr")
        .expect("AlignedHdr struct");
    assert!(hdr.is_repr_c);
    assert!(hdr.is_packed);
    assert_eq!(hdr.align, Some(16));

    assert_eq!(layout_prog.comptime_asserts.len(), 1);
    let align_ca = &layout_prog.comptime_asserts[0];
    assert_eq!(align_ca.type_name, "AlignedHdr");
    assert!(align_ca.is_align);
    assert_eq!(align_ca.expected, 16);
}

#[test]
fn freestanding_runtime_header_compiles_cleanly_with_zero_libc_symbols() {
    let dir = TempTestDir::new("rt_header");
    write_freestanding_runtime_header(&dir.path).expect("write freestanding header");

    let c_body = r#"
typedef struct DummyRegs {
    volatile uint8_t thr;
} DummyRegs;

uint64_t exercise_freestanding_rt(uint64_t x, uint64_t y, bool trigger_trap) {
    FaroUnit u;
    u._unused = 0u;
    (void)u;

    FaroStr s = faro_str_static("hello, faro", 11u);
    FaroStr sub = faro_str_slice(s, 0u, 5u, "test.faro", 10u);
    FaroStr expected = faro_str_static("hello", 5u);
    if (!faro_str_eq(sub, expected) || faro_str_is_empty(sub) || faro_str_len(sub) != 5u) {
        faro_trap("assert", "unexpected slice", "test.faro", 14u);
    }
    FaroSlice bytes = faro_str_as_bytes(sub);
    faro_slice_bounds_check(0u, bytes.len, "test.faro", 17u);
    uint8_t b0 = faro_str_byte_at(sub, 0u, "test.faro", 18u);

    int8_t a8 = faro_add_i8(1, 2, "test.faro", 20u);
    int16_t a16 = faro_sub_i16(10, 3, "test.faro", 21u);
    int32_t a32 = faro_mul_i32(4, 5, "test.faro", 22u);
    int64_t a64 = faro_div_i64(20, 4, "test.faro", 23u);
    intptr_t ais = faro_rem_isize(17, 5, "test.faro", 24u);
    int64_t neg64 = faro_neg_i64(-a64, "test.faro", 25u);

    uint8_t u8v = faro_add_u8(b0, (uint8_t)a8, "test.faro", 27u);
    uint16_t u16v = faro_sub_u16(20u, (uint16_t)a16, "test.faro", 28u);
    uint32_t u32v = faro_mul_u32(2u, (uint32_t)a32, "test.faro", 29u);
    uint64_t u64v = faro_div_u64(x + y, 2u, "test.faro", 30u);
    size_t usz = faro_rem_usize((size_t)ais + 10u, 7u, "test.faro", 31u);

    if (trigger_trap) {
        faro_trap("manual", "forced trap", "test.faro", 34u);
    }

    FaroPanicInfo pi;
    pi.message = sub;
    pi.file = faro_str_static("test.faro", 9u);
    pi.line = 40u;

    return u64v + (uint64_t)u8v + (uint64_t)u16v + (uint64_t)u32v + (uint64_t)usz +
           (uint64_t)neg64 + (uint64_t)pi.line;
}
"#;

    let mut cfg = CcConfig::default();
    cfg.flags.push("-Wpedantic".to_string());

    // 1. Default mode (no FARO_HAS_PANIC_HANDLER -> __builtin_trap + infinite loop).
    let c_default = dir.path.join("fs_default.c");
    let obj_default = dir.path.join("fs_default.o");
    fs::write(
        &c_default,
        format!("#include \"faro_rt_freestanding.h\"\n{c_body}"),
    )
    .expect("write fs_default.c");
    compile_c11_freestanding_obj(&c_default, &obj_default, &cfg)
        .expect("compile freestanding default object");

    // 2. With FARO_HAS_PANIC_HANDLER defined -> routes faro_trap to faro_user_panic_handler.
    let c_panic = dir.path.join("fs_panic.c");
    let obj_panic = dir.path.join("fs_panic.o");
    let panic_src = format!(
        "#define FARO_HAS_PANIC_HANDLER 1\n#include \"faro_rt_freestanding.h\"\n\n\
         _Noreturn void faro_user_panic_handler(FaroPanicInfo info) {{\n\
             (void)info;\n\
             for (;;) {{}}\n\
         }}\n{c_body}"
    );
    fs::write(&c_panic, panic_src).expect("write fs_panic.c");
    compile_c11_freestanding_obj(&c_panic, &obj_panic, &cfg)
        .expect("compile freestanding panic-handler object");

    let forbidden = [
        "malloc", "free", "printf", "exit", "strlen", "memcmp", "faro_rc_",
    ];
    for obj in [&obj_default, &obj_panic] {
        let nm_out = Command::new("nm")
            .arg("-u")
            .arg(obj)
            .output()
            .expect("invoke nm -u");
        assert!(
            nm_out.status.success(),
            "nm -u failed for {}: {}",
            obj.display(),
            String::from_utf8_lossy(&nm_out.stderr)
        );
        let undefs = String::from_utf8_lossy(&nm_out.stdout);
        for sym in forbidden {
            assert!(
                !undefs.contains(sym),
                "unexpected undefined symbol `{sym}` in {}:\n{undefs}",
                obj.display()
            );
        }
    }
}

fn freestanding_opts() -> CodegenOptions {
    CodegenOptions {
        emit_main: false,
        emit_tests: false,
        check_leaks: false,
        contract_mode: ContractMode::All,
        test_filter: None,
        freestanding: true,
        ..Default::default()
    }
}

fn nm_has_defined_symbol(nm_stdout: &str, sym: &str) -> bool {
    let mac_sym = format!("_{sym}");
    nm_stdout.lines().any(|line| {
        let mut parts = line.split_whitespace().collect::<Vec<_>>();
        if parts.is_empty() {
            return false;
        }
        let name = parts.pop().unwrap_or("");
        let kind = parts.pop().unwrap_or("");
        kind != "U" && (name == sym || name == mac_sym)
    })
}

fn nm_has_undefined_symbol(nm_undef_stdout: &str, sym: &str) -> bool {
    let mac_sym = format!("_{sym}");
    nm_undef_stdout.lines().any(|line| {
        let name = line.split_whitespace().last().unwrap_or("");
        name == sym || name == mac_sym
    })
}

#[test]
fn freestanding_05_systems_static_ffi_compiles_with_zero_libc_symbols() {
    let src_05 = include_str!("../../../spec/examples/valid/05_systems_static_ffi.faro");
    let prog_05 = lower_faro("05_systems_static_ffi.faro", src_05);

    let out = emit_c11(&prog_05, &freestanding_opts()).expect("emit_c11 freestanding for 05");
    assert!(
        out.c_source.contains("#define FARO_HAS_PANIC_HANDLER 1"),
        "expected FARO_HAS_PANIC_HANDLER in:\n{}",
        out.c_source
    );
    assert!(
        out.c_source.contains("#include \"faro_rt_freestanding.h\""),
        "expected faro_rt_freestanding.h include"
    );
    assert!(
        !out.c_source.contains("faro_init_globals"),
        "freestanding static constant initializers must not emit faro_init_globals:\n{}",
        out.c_source
    );

    let dir = TempTestDir::new("05_fs");
    write_freestanding_runtime_header(&dir.path).expect("write freestanding header");
    let c_path = dir.path.join("05.c");
    let obj_path = dir.path.join("05.o");
    fs::write(&c_path, &out.c_source).expect("write 05.c");

    compile_c11_freestanding_obj(&c_path, &obj_path, &CcConfig::default())
        .expect("compile 05_systems_static_ffi freestanding object");

    let nm_all = Command::new("nm")
        .arg(&obj_path)
        .output()
        .expect("invoke nm");
    assert!(nm_all.status.success());
    let all_syms = String::from_utf8_lossy(&nm_all.stdout);
    for expected in [
        "faro_ledger_debit",
        "timer_isr",
        "faro_user_panic_handler",
        "on_panic",
    ] {
        assert!(
            nm_has_defined_symbol(&all_syms, expected),
            "expected defined symbol `{expected}` in 05.o:\n{all_syms}"
        );
    }

    let nm_u = Command::new("nm")
        .arg("-u")
        .arg(&obj_path)
        .output()
        .expect("invoke nm -u");
    assert!(nm_u.status.success());
    let undef_syms = String::from_utf8_lossy(&nm_u.stdout);
    assert!(
        nm_has_undefined_symbol(&undef_syms, "memcmp"),
        "expected extern `memcmp` in undefined symbols of 05.o:\n{undef_syms}"
    );
    for forbidden in ["malloc", "free", "printf", "exit", "faro_rc_"] {
        assert!(
            !undef_syms.contains(forbidden),
            "unexpected forbidden symbol `{forbidden}` in 05.o:\n{undef_syms}"
        );
    }
}

#[test]
fn freestanding_06_kernel_uart_compiles_with_zero_libc_symbols() {
    let src_06 = include_str!("../../../spec/examples/valid/06_kernel_uart.faro");
    let prog_06 = lower_faro("06_kernel_uart.faro", src_06);

    let out = emit_c11(&prog_06, &freestanding_opts()).expect("emit_c11 freestanding for 06");
    assert!(
        out.c_source
            .contains("_Static_assert(sizeof(Ns16550Regs) == 6"),
        "expected _Static_assert(sizeof(Ns16550Regs) == 6 in:\n{}",
        out.c_source
    );

    let dir = TempTestDir::new("06_fs");
    write_freestanding_runtime_header(&dir.path).expect("write freestanding header");
    let c_path = dir.path.join("06.c");
    let obj_path = dir.path.join("06.o");
    fs::write(&c_path, &out.c_source).expect("write 06.c");

    compile_c11_freestanding_obj(&c_path, &obj_path, &CcConfig::default())
        .expect("compile 06_kernel_uart freestanding object");

    let nm_all = Command::new("nm")
        .arg(&obj_path)
        .output()
        .expect("invoke nm");
    assert!(nm_all.status.success());
    let all_syms = String::from_utf8_lossy(&nm_all.stdout);
    assert!(
        nm_has_defined_symbol(&all_syms, "kmain"),
        "expected defined symbol `kmain` in 06.o:\n{all_syms}"
    );

    let nm_u = Command::new("nm")
        .arg("-u")
        .arg(&obj_path)
        .output()
        .expect("invoke nm -u");
    assert!(nm_u.status.success());
    let undef_syms = String::from_utf8_lossy(&nm_u.stdout);
    for forbidden in ["malloc", "free", "printf", "exit", "faro_rc_"] {
        assert!(
            !undef_syms.contains(forbidden),
            "unexpected forbidden symbol `{forbidden}` in 06.o:\n{undef_syms}"
        );
    }
}

#[test]
fn freestanding_rejects_alloc_collections_cleanly() {
    let src = r#"
pub fn use_vec() -> usize uses [Alloc] {
    let v: Vec<u64> = Vec.new()
    return v.len()
}
"#;
    let prog = lower_faro("vec_fs.faro", src);
    let err = emit_c11(&prog, &freestanding_opts()).unwrap_err();
    assert!(
        err.contains("Alloc") && err.contains("freestanding"),
        "expected clean Alloc/freestanding error, got: {err}"
    );

    let closure_src = r#"
pub fn use_closure(x: i64) -> i64 {
    let f = |y| x + y
    return f(1)
}
"#;
    let closure_prog = lower_faro("closure_fs.faro", closure_src);
    let cerr = emit_c11(&closure_prog, &freestanding_opts()).unwrap_err();
    assert!(
        cerr.contains("Alloc") && cerr.contains("freestanding"),
        "expected clean closure Alloc/freestanding error, got: {cerr}"
    );
}

#[test]
fn freestanding_packed_align_and_atomic_ops_compile_with_pedantic() {
    let src = r#"
@repr(C)
@packed
@align(16)
pub struct AlignedHdr {
    tag: u8,
    val: u64,
}

comptime {
    assert(size_of(AlignedHdr) == 16)
    assert(align_of(AlignedHdr) == 16)
}

static COUNTER: Atomic<u64> = Atomic.new(10)

@export("C")
pub fn step_counter(delta: u64) -> u64 uses [Global] {
    let prev = COUNTER.fetch_add(delta, Ordering.AcqRel)
    let cur = COUNTER.load(Ordering.Acquire)
    COUNTER.store(cur + 1, Ordering.Release)
    return prev
}
"#;
    let prog = lower_faro("packed_align_atomic.faro", src);
    let out = emit_c11(&prog, &freestanding_opts()).expect("emit_c11");
    assert!(out.c_source.contains("__attribute__((packed))"));
    assert!(out.c_source.contains("__attribute__((aligned(16)))"));
    assert!(out
        .c_source
        .contains("_Static_assert(sizeof(AlignedHdr) == 16"));
    assert!(out
        .c_source
        .contains("_Static_assert(_Alignof(AlignedHdr) == 16"));
    assert!(out
        .c_source
        .contains("atomic_fetch_add_explicit(&faro_static_COUNTER"));

    let dir = TempTestDir::new("packed_align");
    write_freestanding_runtime_header(&dir.path).expect("write freestanding header");
    let c_path = dir.path.join("packed.c");
    let obj_path = dir.path.join("packed.o");
    fs::write(&c_path, &out.c_source).expect("write packed.c");

    let mut cfg = CcConfig::default();
    cfg.flags.push("-Wpedantic".to_string());
    compile_c11_freestanding_obj(&c_path, &obj_path, &cfg)
        .expect("compile packed/aligned/atomic object with -Wpedantic");
}

#[test]
fn freestanding_uart_driver_and_atomic_isr_execute_against_ram_mmio() {
    let src = r#"
@repr(C)
pub struct Ns16550Regs {
    thr: Volatile<u8>,
    _reserved: [u8; 4],
    lsr: Volatile<u8>,
}

comptime { assert(size_of(Ns16550Regs) == 6) }

static TICKS: Atomic<u64> = Atomic.new(0)

extern "C" {
    fn memcmp(a: Ptr<u8>, b: Ptr<u8>, n: usize) -> i32
    fn host_panic_hook(code: i32) -> Never
}

pub cap Uart {
    fn write_byte(inout self, b: u8)
}

pub unique struct Ns16550 {
    regs: Mmio<Ns16550Regs>,
}

impl Ns16550 {
    pub fn new(take regs: Mmio<Ns16550Regs>) -> Ns16550 {
        return Ns16550(regs: regs)
    }

    pub fn discard(take self) {
    }
}

impl Uart for Ns16550 uses [Hardware] {
    fn write_byte(inout self, b: u8) {
        while (self.regs.lsr.read() & 0x20) == 0 {}
        self.regs.thr.write(b)
    }
}

@export("C")
pub fn write_uart_byte(base_addr: usize, b: u8) uses [Hardware] {
    let regs: Mmio<Ns16550Regs> = unsafe { Hardware.map(base_addr) }
    let mut uart0 = Ns16550.new(regs)
    with { Uart: inout uart0 } {
        Uart.write_byte(b)
    }
    uart0.discard()
}

@interrupt
pub fn timer_isr() uses [Global] {
    TICKS.fetch_add(1, Ordering.Relaxed)
}

@export("C")
pub fn read_ticks() -> u64 uses [Global] {
    return TICKS.load(Ordering.Acquire)
}

@export("C")
pub fn check_memcmp(a: Ptr<u8>, b: Ptr<u8>, n: usize) -> i32 uses [Ffi] {
    return unsafe { memcmp(a, b, n) }
}

@export("C")
pub fn checked_add_u64(a: u64, b: u64) -> u64 {
    return a + b
}

@panic_handler
pub fn on_panic(info: PanicInfo) -> Never uses [Ffi] {
    unsafe { host_panic_hook(77) }
}
"#;

    let prog = lower_faro("live_driver.faro", src);
    let opts = CodegenOptions {
        emit_main: false,
        emit_tests: false,
        check_leaks: false,
        contract_mode: ContractMode::PubOnly,
        test_filter: None,
        freestanding: true,
        ..Default::default()
    };
    let out = emit_c11(&prog, &opts).expect("emit_c11 freestanding live driver");

    let dir = TempTestDir::new("live_exec");
    write_freestanding_runtime_header(&dir.path).expect("write freestanding header");

    let driver_c = dir.path.join("driver.c");
    let driver_o = dir.path.join("driver.o");
    fs::write(&driver_c, &out.c_source).expect("write driver.c");
    compile_c11_freestanding_obj(&driver_c, &driver_o, &CcConfig::default())
        .expect("compile freestanding driver.o");

    let nm_u = Command::new("nm")
        .arg("-u")
        .arg(&driver_o)
        .output()
        .expect("invoke nm -u on driver.o");
    assert!(
        nm_u.status.success(),
        "nm -u failed: {}",
        String::from_utf8_lossy(&nm_u.stderr)
    );
    let undef_syms = String::from_utf8_lossy(&nm_u.stdout);
    for forbidden in ["malloc", "free", "printf", "exit", "faro_rc_"] {
        assert!(
            !undef_syms.contains(forbidden),
            "unexpected forbidden symbol `{forbidden}` in driver.o:\n{undef_syms}"
        );
    }

    let host_c = dir.path.join("host_mmio.c");
    let host_bin = dir.path.join("host_mmio");
    let host_src = r#"
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

_Noreturn void host_panic_hook(int32_t code) {
    exit(code);
}

extern void write_uart_byte(size_t, uint8_t);
extern void timer_isr(void);
extern uint64_t read_ticks(void);
extern int32_t check_memcmp(const uint8_t *, const uint8_t *, size_t);
extern uint64_t checked_add_u64(uint64_t, uint64_t);

int main(int argc, char **argv) {
    struct {
        uint8_t thr;
        uint8_t reserved[4];
        uint8_t lsr;
    } regs = { 0, {0}, 0x20 };

    if (sizeof(regs) != 6) {
        return 1;
    }

    write_uart_byte((size_t)(uintptr_t)&regs, (uint8_t)'F');
    if (regs.thr != (uint8_t)'F') {
        return 2;
    }

    timer_isr();
    timer_isr();
    timer_isr();
    if (read_ticks() != 3u) {
        return 3;
    }

    if (check_memcmp((const uint8_t *)"abc", (const uint8_t *)"abc", 3) != 0) {
        return 4;
    }
    if (check_memcmp((const uint8_t *)"abc", (const uint8_t *)"abd", 3) == 0) {
        return 5;
    }

    if (checked_add_u64(10u, 20u) != 30u) {
        return 6;
    }

    if (argc > 1 && strcmp(argv[1], "--panic") == 0) {
        (void)checked_add_u64(UINT64_MAX, 1u);
        return 7;
    }

    return 0;
}
"#;
    fs::write(&host_c, host_src).expect("write host_mmio.c");

    let cc = CcConfig::default().compiler;
    let link_out = Command::new(&cc)
        .args([
            "-std=c11",
            "-Wall",
            "-Wextra",
            "-Werror",
            host_c.to_str().expect("host_mmio.c path"),
            driver_o.to_str().expect("driver.o path"),
            "-o",
            host_bin.to_str().expect("host_mmio path"),
        ])
        .output()
        .expect("invoke cc to link host_mmio");
    assert!(
        link_out.status.success(),
        "host_mmio link failed:\n{}",
        String::from_utf8_lossy(&link_out.stderr)
    );

    let normal_run = Command::new(&host_bin)
        .output()
        .expect("run host_mmio normally");
    assert_eq!(
        normal_run.status.code(),
        Some(0),
        "expected normal host_mmio run to exit 0, got {:?}\nstderr: {}",
        normal_run.status.code(),
        String::from_utf8_lossy(&normal_run.stderr)
    );

    let panic_run = Command::new(&host_bin)
        .arg("--panic")
        .output()
        .expect("run host_mmio --panic");
    assert_eq!(
        panic_run.status.code(),
        Some(77),
        "expected host_mmio --panic to exit 77 via @panic_handler -> host_panic_hook(77), got {:?}\nstderr: {}",
        panic_run.status.code(),
        String::from_utf8_lossy(&panic_run.stderr)
    );
}

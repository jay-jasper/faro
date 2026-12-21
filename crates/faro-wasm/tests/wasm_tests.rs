use faro_check::{check_workspace_detailed, SourceFile};
use faro_mir::{lower_workspace, MirProgram};
use faro_wasm::{
    emit_wasm_module, encode_i32_leb128, encode_i64_leb128, encode_u32_leb128, WasmError,
};
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempWasmFile {
    path: PathBuf,
}

impl TempWasmFile {
    fn new(name: &str, bytes: &[u8]) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "faro_wasm_test_{}_{}_{}.wasm",
            name,
            std::process::id(),
            seq
        ));
        fs::write(&path, bytes).expect("write temp wasm file");
        Self { path }
    }
}

impl Drop for TempWasmFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn compile_faro_to_wasm(src: &str) -> Result<Vec<u8>, WasmError> {
    let checked = check_workspace_detailed(&[SourceFile {
        name: "test.faro".to_string(),
        content: src.to_string(),
    }]);
    assert!(
        checked.diagnostics.is_empty(),
        "unexpected check diagnostics: {:?}",
        checked.diagnostics
    );
    let mir: MirProgram = lower_workspace(&checked).expect("lower MIR");
    emit_wasm_module(&mir)
}

#[test]
fn leb128_encoders_produce_canonical_bytes() {
    let mut buf = Vec::new();
    encode_u32_leb128(0, &mut buf);
    assert_eq!(buf, [0x00]);

    buf.clear();
    encode_u32_leb128(624485, &mut buf);
    assert_eq!(buf, [0xE5, 0x8E, 0x26]);

    buf.clear();
    encode_u32_leb128(u32::MAX, &mut buf);
    assert_eq!(buf, [0xFF, 0xFF, 0xFF, 0xFF, 0x0F]);

    buf.clear();
    encode_i32_leb128(0, &mut buf);
    assert_eq!(buf, [0x00]);

    buf.clear();
    encode_i32_leb128(-1, &mut buf);
    assert_eq!(buf, [0x7F]);

    buf.clear();
    encode_i32_leb128(64, &mut buf);
    assert_eq!(buf, [0xC0, 0x00]);

    buf.clear();
    encode_i32_leb128(-64, &mut buf);
    assert_eq!(buf, [0x40]);

    buf.clear();
    encode_i32_leb128(-65, &mut buf);
    assert_eq!(buf, [0xBF, 0x7F]);

    buf.clear();
    encode_i32_leb128(-123456, &mut buf);
    assert_eq!(buf, [0xC0, 0xBB, 0x78]);

    buf.clear();
    encode_i64_leb128(i64::MIN, &mut buf);
    assert_eq!(
        buf,
        [0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x7F]
    );

    buf.clear();
    encode_i64_leb128(i64::MAX, &mut buf);
    assert_eq!(
        buf,
        [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00]
    );
}

#[test]
fn emits_valid_wasm_header_and_empty_module() {
    let mir = MirProgram::new();
    let wasm = emit_wasm_module(&mir).expect("emit empty wasm");
    assert_eq!(&wasm[..8], b"\0asm\x01\x00\x00\x00");
}

#[test]
fn wasm_executes_live_in_node() {
    let src = r#"
pub fn add(a: i64, b: i64) -> i64 {
    return a + b
}

pub fn fib(n: i64) -> i64 {
    if n <= 1 {
        return n
    }
    return fib(n - 1) + fib(n - 2)
}

pub fn gcd(a: i64, b: i64) -> i64 {
    let mut x = a
    let mut y = b
    while y != 0 {
        let t = x % y
        x = y
        y = t
    }
    return x
}

pub fn sum_to(n: i64) -> i64 {
    let mut acc: i64 = 0
    let mut i: i64 = 1
    while i <= n {
        if i % 2 == 0 {
            acc = acc + i
        } else {
            acc = acc + i
        }
        i = i + 1
    }
    return acc
}

pub fn compute(x: i64) -> i64 {
    return fib(x) + gcd(48, 18)
}
"#;

    let wasm = compile_faro_to_wasm(src).expect("compile wasm");
    assert_eq!(&wasm[..8], b"\0asm\x01\x00\x00\x00");

    let file = TempWasmFile::new("live_node", &wasm);
    let script = r#"
const fs = require('fs');
const assert = require('assert');
(async () => {
  const bytes = fs.readFileSync(process.argv[1]);
  const { instance } = await WebAssembly.instantiate(bytes);
  const e = instance.exports;
  assert.ok(e.memory instanceof WebAssembly.Memory);
  assert.strictEqual(e.add(19n, 23n), 42n);
  assert.strictEqual(e.fib(10n), 55n);
  assert.strictEqual(e.gcd(48n, 18n), 6n);
  assert.strictEqual(e.sum_to(10n), 55n);
  assert.strictEqual(e.compute(10n), 61n);
  console.log('NODE_WASM_OK');
})().catch((err) => {
  console.error(err);
  process.exit(1);
});
"#;

    let output = Command::new("node")
        .arg("-e")
        .arg(script)
        .arg(&file.path)
        .output()
        .expect("run node");
    assert!(
        output.status.success(),
        "node failed: stdout={}, stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("NODE_WASM_OK"), "stdout={stdout}");
}

#[test]
fn wasm_supports_signed_unsigned_floats_casts_consts_assert_and_skips_tests() {
    let src = r#"
const SCALE: i64 = 3

pub fn signed_div(a: i32, b: i32) -> i32 {
    return a / b
}

pub fn unsigned_shr(a: u32, shift: u32) -> u32 {
    return a >> shift
}

pub fn mix_cast_and_const(x: i32) -> i64 {
    return i64.from_i32(x) * SCALE
}

pub fn float_ops(a: f64, b: f64) -> f64 {
    return (a + b) * 2.0
}

pub fn bool_logic(a: bool, b: bool) -> bool {
    return !a || (a && b)
}

pub fn checked_positive(x: i64) -> i64 {
    assert(x > 0)
    return -x
}

@test
fn skipped_test_with_string() {
    let s: String = "ignored".to_string()
    assert(s.len() == 7)
}
"#;

    let wasm = compile_faro_to_wasm(src).expect("compile wasm with mixed scalar types");
    let file = TempWasmFile::new("mixed_node", &wasm);
    let script = r#"
const fs = require('fs');
const assert = require('assert');
(async () => {
  const bytes = fs.readFileSync(process.argv[1]);
  const { instance } = await WebAssembly.instantiate(bytes);
  const e = instance.exports;
  assert.strictEqual(e.skipped_test_with_string, undefined);
  assert.strictEqual(e.signed_div(-10, 3), -3);
  assert.strictEqual(e.unsigned_shr(-1, 1) >>> 0, 0x7fffffff);
  assert.strictEqual(e.mix_cast_and_const(-4), -12n);
  assert.strictEqual(e.float_ops(1.5, 2.5), 8.0);
  assert.strictEqual(e.bool_logic(0, 0), 1);
  assert.strictEqual(e.bool_logic(1, 0), 0);
  assert.strictEqual(e.bool_logic(1, 1), 1);
  assert.strictEqual(e.checked_positive(7n), -7n);
  assert.throws(() => e.checked_positive(0n), WebAssembly.RuntimeError);
  console.log('MIXED_WASM_OK');
})().catch((err) => {
  console.error(err);
  process.exit(1);
});
"#;

    let output = Command::new("node")
        .arg("-e")
        .arg(script)
        .arg(&file.path)
        .output()
        .expect("run node");
    assert!(
        output.status.success(),
        "node failed: stdout={}, stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn wasm_rejects_unsupported_string_return() {
    let src = r#"
pub fn greet(s: str) -> str {
    return s
}
"#;
    let err = compile_faro_to_wasm(src).expect_err("expected unsupported string error");
    assert!(
        err.message.contains("string") || err.message.contains("unsupported"),
        "unexpected error: {}",
        err.message
    );
}

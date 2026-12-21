use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use faro_c11::{compile_c11_exe, emit_c11, write_runtime_files, CcConfig, CodegenOptions};
use faro_check::{check_workspace_detailed, SourceFile};
use faro_mir::{lower_workspace, ContractMode};
use faro_pkg::resolve_project;

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempTestDir {
    path: PathBuf,
}

impl TempTestDir {
    fn new(label: &str) -> Self {
        let pid = std::process::id();
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("faro_selfhost_boot_{label}_{pid}_{seq}"));
        fs::create_dir_all(&path).expect("create unique temp test dir");
        Self { path }
    }
}

impl Drop for TempTestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .to_path_buf()
}

fn faroc_src_paths(root: &Path) -> Vec<PathBuf> {
    [
        "selfhost/faroc/src/ast.faro",
        "selfhost/faroc/src/lexer.faro",
        "selfhost/faroc/src/parser.faro",
        "selfhost/faroc/src/codegen.faro",
        "selfhost/faroc/src/main.faro",
    ]
    .iter()
    .map(|rel| root.join(rel))
    .collect()
}

fn cc_compiler() -> String {
    std::env::var("CC")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "cc".to_string())
}

fn compile_c11_direct(c_src: &Path, rt_dir: &Path, out_exe: &Path) {
    let rt_c = rt_dir.join("faro_rt.c");
    let output = Command::new(cc_compiler())
        .args([
            "-std=c11", "-Wall", "-Wextra", "-Werror", "-O2", "-pthread", "-I",
        ])
        .arg(rt_dir)
        .arg(c_src)
        .arg(&rt_c)
        .arg("-o")
        .arg(out_exe)
        .output()
        .expect("invoke C11 compiler");
    assert!(
        output.status.success(),
        "C11 compile failed for {} (status {}):\nstdout:\n{}\nstderr:\n{}",
        c_src.display(),
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn run_checked(cmd: &mut Command, label: &str) -> Output {
    let output = cmd
        .output()
        .unwrap_or_else(|e| panic!("failed to run {label}: {e}"));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "{label} failed (status {}):\nstdout:\n{stdout}\nstderr:\n{stderr}",
        output.status
    );
    assert!(
        !stderr.contains("FARO_LEAK") && !stderr.contains("leak"),
        "{label} reported leaks on stderr:\n{stderr}"
    );
    output
}

#[test]
fn three_stage_bootstrap_fixed_point_and_zero_leaks() {
    let tmp = TempTestDir::new("3stage");
    let root = repo_root();
    let rt_dir = tmp.path.join("rt");
    write_runtime_files(&rt_dir).expect("write_runtime_files");

    // Stage 0 -> Stage 1: compile selfhost/faroc with Rust stage0 compiler.
    let manifest_path = root.join("selfhost/faroc/faro.toml");
    let proj = resolve_project(&manifest_path).expect("resolve selfhost/faroc/faro.toml");
    let proj_srcs = proj.all_src_files();
    assert!(!proj_srcs.is_empty(), "expected selfhost/faroc sources");

    let source_files: Vec<SourceFile> = proj_srcs
        .iter()
        .map(|p| SourceFile {
            name: p.to_string_lossy().to_string(),
            content: fs::read_to_string(p).unwrap_or_else(|e| panic!("read {}: {e}", p.display())),
        })
        .collect();

    let checked = check_workspace_detailed(&source_files);
    assert!(
        checked.diagnostics.is_empty(),
        "unexpected check diagnostics for selfhost/faroc: {:?}",
        checked.diagnostics
    );
    let mir = lower_workspace(&checked).expect("lower selfhost/faroc");
    let emitted = emit_c11(
        &mir,
        &CodegenOptions {
            emit_main: true,
            emit_tests: false,
            check_leaks: true,
            contract_mode: ContractMode::None,
            ..Default::default()
        },
    )
    .expect("emit_c11 for stage 1");

    let faroc1_c = tmp.path.join("faroc1.c");
    let faroc1_bin = tmp.path.join("faroc1");
    fs::write(&faroc1_c, &emitted.c_source).expect("write faroc1.c");
    compile_c11_exe(&faroc1_c, &faroc1_bin, &CcConfig::default().with_opt(2))
        .expect("compile faroc1");

    let faroc_srcs = faroc_src_paths(&root);

    // Stage 1 -> Stage 2: faroc1 emits faroc2.c with leak checking, cc builds faroc2.
    let faroc2_c = tmp.path.join("faroc2.c");
    let mut cmd1 = Command::new(&faroc1_bin);
    cmd1.arg("emit-c")
        .arg("--check-leaks")
        .arg("-o")
        .arg(&faroc2_c);
    for p in &faroc_srcs {
        cmd1.arg(p);
    }
    run_checked(&mut cmd1, "stage1 emit-c");

    let faroc2_bin = tmp.path.join("faroc2");
    compile_c11_direct(&faroc2_c, &rt_dir, &faroc2_bin);

    // Stage 2 -> Stage 3: faroc2 builds faroc3, faroc3 emits faroc3_check.c.
    let faroc3_bin = tmp.path.join("faroc3");
    let mut cmd2 = Command::new(&faroc2_bin);
    cmd2.arg("build")
        .arg("--check-leaks")
        .arg("--rt")
        .arg(&rt_dir)
        .arg("-o")
        .arg(&faroc3_bin);
    for p in &faroc_srcs {
        cmd2.arg(p);
    }
    run_checked(&mut cmd2, "stage2 build faroc3");

    let faroc3_check_c = tmp.path.join("faroc3_check.c");
    let mut cmd3 = Command::new(&faroc3_bin);
    cmd3.arg("emit-c")
        .arg("--check-leaks")
        .arg("-o")
        .arg(&faroc3_check_c);
    for p in &faroc_srcs {
        cmd3.arg(p);
    }
    run_checked(&mut cmd3, "stage3 emit-c");

    // Fixed-point check: stage2 C output == stage3 C output == frozen bootstrap/faroc.c.
    let bytes_stage2 = fs::read(&faroc2_c).expect("read faroc2.c");
    let bytes_stage3 = fs::read(&faroc3_check_c).expect("read faroc3_check.c");
    let bytes_seed = fs::read(root.join("bootstrap/faroc.c")).expect("read bootstrap/faroc.c");

    assert_eq!(
        bytes_stage2, bytes_stage3,
        "fixed-point mismatch: faroc2.c != faroc3_check.c"
    );
    assert_eq!(
        bytes_stage2, bytes_seed,
        "bootstrap seed mismatch: faroc2.c != bootstrap/faroc.c"
    );

    // Functional end-to-end smoke test compiled & linked by faroc3.
    let smoke_src = r#"enum Mode {
    Add,
    Double,
}

struct Pair {
    a: i64,
    b: i64,
}

fn eval_pair(mode: Mode, p: Pair) -> i64 {
    match mode {
        Mode.Add => return p.a + p.b,
        Mode.Double => return (p.a + p.b) * 2,
    }
}

pub fn main() uses [Alloc, Io] {
    let mut nums: Vec<i64> = Vec.new()
    nums.push(10)
    nums.push(25)
    nums.push(7)

    let mut total: i64 = 0
    let mut i: usize = 0
    while i < nums.len() {
        total = total + nums[i]
        i = i + 1
    }

    let p = Pair(a: total, b: 8)
    let r1 = eval_pair(Mode.Add, p)
    let r2 = eval_pair(Mode.Double, p)

    let mut sb = StringBuilder.new()
    sb.push_str("sum=")
    sb.push_str(total.to_string().as_str())
    sb.push_str(" add=")
    sb.push_str(r1.to_string().as_str())
    sb.push_str(" dbl=")
    sb.push_str(r2.to_string().as_str())
    sb.push_str("\n")
    let line = sb.finish()
    Io.print(line.as_str())
}
"#;
    let smoke_faro = tmp.path.join("smoke.faro");
    let smoke_bin = tmp.path.join("smoke");
    fs::write(&smoke_faro, smoke_src).expect("write smoke.faro");

    let mut build_smoke = Command::new(&faroc3_bin);
    build_smoke
        .arg("build")
        .arg("--check-leaks")
        .arg("--rt")
        .arg(&rt_dir)
        .arg("-o")
        .arg(&smoke_bin)
        .arg(&smoke_faro);
    run_checked(&mut build_smoke, "faroc3 build smoke.faro");

    let smoke_out = run_checked(&mut Command::new(&smoke_bin), "run smoke");
    assert_eq!(
        String::from_utf8_lossy(&smoke_out.stdout),
        "sum=42 add=50 dbl=100\n"
    );
}

#[test]
fn bootstrap_c11_seed_compiles_without_rust_and_reproduces_fixed_point() {
    let tmp = TempTestDir::new("seed");
    let root = repo_root();
    let seed_c = root.join("bootstrap/faroc.c");
    let rt_dir = root.join("runtime");
    let seed_bin = tmp.path.join("faroc_seed");

    // Compile bootstrap/faroc.c directly with C11 compiler and runtime sources (no Rust).
    compile_c11_direct(&seed_c, &rt_dir, &seed_bin);

    let ver_out = run_checked(
        Command::new(&seed_bin).arg("--version"),
        "faroc_seed --version",
    );
    assert_eq!(
        String::from_utf8_lossy(&ver_out.stdout).trim(),
        "faroc 0.1.0-selfhost"
    );

    let seed_next_c = tmp.path.join("seed_next.c");
    let mut emit_cmd = Command::new(&seed_bin);
    emit_cmd
        .arg("emit-c")
        .arg("--check-leaks")
        .arg("-o")
        .arg(&seed_next_c);
    for p in &faroc_src_paths(&root) {
        emit_cmd.arg(p);
    }
    run_checked(&mut emit_cmd, "faroc_seed emit-c");

    let bytes_seed = fs::read(&seed_c).expect("read bootstrap/faroc.c");
    let bytes_next = fs::read(&seed_next_c).expect("read seed_next.c");
    assert_eq!(
        bytes_next, bytes_seed,
        "seed_next.c != bootstrap/faroc.c (zero-Rust fixed-point mismatch)"
    );
}

#[test]
fn faroc3_compiles_payload_enums_impl_for_and_contracts() {
    let tmp = TempTestDir::new("m6_features");
    let root = repo_root();
    let seed_c = root.join("bootstrap/faroc.c");
    let rt_dir = tmp.path.join("rt");
    write_runtime_files(&rt_dir).expect("write_runtime_files");

    let faroc2_bin = tmp.path.join("faroc2");
    compile_c11_direct(&seed_c, &rt_dir, &faroc2_bin);

    let faroc3_bin = tmp.path.join("faroc3");
    let faroc_srcs = faroc_src_paths(&root);
    let mut build_faroc3 = Command::new(&faroc2_bin);
    build_faroc3
        .arg("build")
        .arg("--check-leaks")
        .arg("--rt")
        .arg(&rt_dir)
        .arg("-o")
        .arg(&faroc3_bin);
    for p in &faroc_srcs {
        build_faroc3.arg(p);
    }
    run_checked(&mut build_faroc3, "faroc2 build faroc3");

    let app_src = r#"enum Msg {
    Text(String),
    Pair(i64, String),
    Empty,
}

impl Msg {
    pub fn describe(self) -> String uses [Alloc] {
        match self {
            Msg.Text(s) => return s,
            Msg.Pair(n, label) => {
                let mut sb = StringBuilder.new()
                sb.push_str(label.as_str())
                sb.push_str(":")
                sb.push_str(n.to_string().as_str())
                return sb.finish()
            },
            Msg.Empty => return "empty".to_string(),
        }
    }
}

struct Counter {
    val: i64,
}

impl Counter {
    pub fn add(inout self, delta: i64) {
        self.val = self.val + delta
    }

    pub fn get(self) -> i64 {
        return self.val
    }
}

fn bounded_sum(limit: i64) -> i64
contract {
    require limit >= 0
    ensure result >= 0
} {
    let mut acc: i64 = 0
    for i in 0..5 {
        if i == 2 {
            continue
        }
        acc = acc + i
    }
    for j in 0..=3 {
        if j > limit {
            break
        }
        acc = acc + j
    }
    return acc
}

pub fn main() uses [Alloc, Io] {
    let mut s0 = StringBuilder.new()
    s0.push_str("hel")
    s0.push_str("lo")
    let m1 = Msg.Text(s0.finish())

    let mut s1 = StringBuilder.new()
    s1.push_str("ans")
    let m2 = Msg.Pair(42, s1.finish())

    let m3 = Msg.Empty

    let mut msgs: Vec<Msg> = Vec.new()
    msgs.push(m1)
    msgs.push(m2)
    msgs.push(m3)

    let mut c = Counter(val: 10)
    c.add(bounded_sum(2))
    let total = c.get()

    let mut sb = StringBuilder.new()
    sb.push_str(msgs[0].describe().as_str())
    sb.push_str("|")
    sb.push_str(msgs[1].describe().as_str())
    sb.push_str("|")
    sb.push_str(msgs[2].describe().as_str())
    sb.push_str("|")
    sb.push_str(total.to_string().as_str())
    sb.push_str("\n")
    let out = sb.finish()
    Io.print(out.as_str())
}
"#;
    let app_faro = tmp.path.join("m6_app.faro");
    let app_bin = tmp.path.join("m6_app");
    fs::write(&app_faro, app_src).expect("write m6_app.faro");

    let audit_out = run_checked(
        Command::new(&faroc3_bin).arg("audit").arg(&app_faro),
        "faroc3 audit m6_app.faro",
    );
    assert_eq!(
        String::from_utf8_lossy(&audit_out.stdout).trim(),
        r#"{"ok":true,"structs":1,"enums":1,"fns":5,"contracted_fns":1}"#
    );

    let mut build_app = Command::new(&faroc3_bin);
    build_app
        .arg("build")
        .arg("--check-leaks")
        .arg("--rt")
        .arg(&rt_dir)
        .arg("-o")
        .arg(&app_bin)
        .arg(&app_faro);
    run_checked(&mut build_app, "faroc3 build m6_app.faro");

    let app_out = run_checked(&mut Command::new(&app_bin), "run m6_app");
    // 0+1+3+4 = 8; 0+1+2 = 3; 10 + 8 + 3 = 21
    assert_eq!(
        String::from_utf8_lossy(&app_out.stdout),
        "hello|ans:42|empty|21\n"
    );
}

#[test]
fn bootstrap_c11_seed_runs_all_6_std_packages_zero_rust_zero_leaks() {
    let tmp = TempTestDir::new("seed_std6");
    let root = repo_root();
    let seed_c = root.join("bootstrap/faroc.c");
    let rt_dir = root.join("runtime");
    let seed_bin = tmp.path.join("faroc_seed");

    // Compile bootstrap/faroc.c directly with C11 compiler and runtime sources (ZERO Rust!).
    compile_c11_direct(&seed_c, &rt_dir, &seed_bin);

    let suites: &[(&str, &[&str], &str)] = &[
        (
            "std/core",
            &[
                "std/core/src/ascii.faro",
                "std/core/src/math.faro",
                "std/core/src/search.faro",
                "std/core/tests/core_test.faro",
            ],
            "5 passed; 0 failed",
        ),
        (
            "std/collections",
            &[
                "std/collections/src/deque.faro",
                "std/collections/src/ordered_map.faro",
                "std/collections/src/set.faro",
                "std/collections/src/sort.faro",
                "std/collections/tests/collections_test.faro",
            ],
            "4 passed; 0 failed",
        ),
        (
            "std/text",
            &[
                "std/text/src/encoding.faro",
                "std/text/src/json.faro",
                "std/text/src/str_ext.faro",
                "std/text/tests/text_test.faro",
            ],
            "6 passed; 0 failed",
        ),
        (
            "std/path",
            &["std/path/src/path.faro", "std/path/tests/path_test.faro"],
            "4 passed; 0 failed",
        ),
        (
            "std/cli",
            &["std/cli/src/cli.faro", "std/cli/tests/cli_test.faro"],
            "3 passed; 0 failed",
        ),
        (
            "std/testing",
            &[
                "std/testing/src/assert.faro",
                "std/testing/tests/testing_test.faro",
            ],
            "3 passed; 0 failed",
        ),
    ];

    for (pkg_name, rel_files, expected_summary) in suites {
        let out_bin = tmp
            .path
            .join(format!("test_{}", pkg_name.replace('/', "_")));
        let mut cmd = Command::new(&seed_bin);
        cmd.arg("test")
            .arg("--rt")
            .arg(&rt_dir)
            .arg("-o")
            .arg(&out_bin);
        for rel in *rel_files {
            cmd.arg(root.join(rel));
        }
        let output = run_checked(&mut cmd, &format!("faroc_seed test {pkg_name}"));
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains(expected_summary),
            "{pkg_name} expected `{expected_summary}` in stdout:\n{stdout}"
        );
    }
}

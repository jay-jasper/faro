use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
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
        let path = std::env::temp_dir().join(format!("faro_std_pkg_{label}_{pid}_{seq}"));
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

fn pedantic_cc() -> CcConfig {
    let mut cfg = CcConfig::default();
    cfg.flags.push("-Wpedantic".to_string());
    cfg
}

#[test]
fn all_std_packages_pass_c11_tests_with_zero_leaks() {
    let root = repo_root();
    let dir = TempTestDir::new("all_std");
    let packages = [
        "std/core",
        "std/collections",
        "std/text",
        "std/path",
        "std/cli",
        "std/testing",
    ];

    let mut total_tests = 0usize;

    for pkg_rel in packages {
        let manifest_path = root.join(pkg_rel).join("faro.toml");
        let proj = resolve_project(&manifest_path)
            .unwrap_or_else(|e| panic!("resolve_project failed for {pkg_rel}: {e}"));
        assert!(
            !proj.root_pkg.test_files.is_empty(),
            "expected tests/*.faro files in {pkg_rel}"
        );

        let test_paths = proj.all_test_files();
        let source_files: Vec<SourceFile> = test_paths
            .iter()
            .map(|p| SourceFile {
                name: p.to_string_lossy().to_string(),
                content: fs::read_to_string(p)
                    .unwrap_or_else(|e| panic!("read {}: {e}", p.display())),
            })
            .collect();

        let checked = check_workspace_detailed(&source_files);
        assert!(
            checked.diagnostics.is_empty(),
            "unexpected check diagnostics for {pkg_rel}: {:?}",
            checked.diagnostics
        );

        let mir =
            lower_workspace(&checked).unwrap_or_else(|e| panic!("lower_workspace {pkg_rel}: {e}"));
        assert!(
            !mir.tests.is_empty(),
            "expected @test functions in {pkg_rel}"
        );

        let expected_tests: Vec<String> = mir
            .tests
            .iter()
            .filter_map(|&fn_id| mir.get_fn(fn_id))
            .map(|f| f.name.clone())
            .collect();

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
        .unwrap_or_else(|e| panic!("emit_c11 failed for {pkg_rel}: {e}"));

        let pkg_dir = dir.path.join(pkg_rel.replace('/', "_"));
        write_runtime_files(&pkg_dir).expect("write_runtime_files");
        let c_path = pkg_dir.join("std_tests.c");
        let exe_path = pkg_dir.join(format!("std_tests{}", std::env::consts::EXE_SUFFIX));
        fs::write(&c_path, &emitted.c_source).expect("write generated test C source");

        compile_c11_exe(&c_path, &exe_path, &pedantic_cc())
            .unwrap_or_else(|e| panic!("C11 compile failed for {pkg_rel}: {e}"));

        let exec_out = Command::new(&exe_path)
            .output()
            .unwrap_or_else(|e| panic!("run C11 tests for {pkg_rel}: {e}"));
        let stdout = String::from_utf8_lossy(&exec_out.stdout);
        let stderr = String::from_utf8_lossy(&exec_out.stderr);

        assert!(
            exec_out.status.success(),
            "{pkg_rel} C11 test runner failed (status {:?}):\nstdout:\n{stdout}\nstderr:\n{stderr}",
            exec_out.status.code()
        );
        assert!(
            !stderr.contains("faro leak check failed"),
            "{pkg_rel} reported live allocations (`faro_rt_live_allocs() != 0`):\n{stderr}"
        );
        assert!(
            !stderr.contains("FARO_TEST_FAIL"),
            "{pkg_rel} reported test failure:\n{stderr}"
        );

        let passed_tests: Vec<String> = stdout
            .lines()
            .filter_map(|line| line.trim_end_matches('\r').strip_prefix("FARO_TEST_PASS "))
            .map(str::to_string)
            .collect();

        assert_eq!(
            passed_tests, expected_tests,
            "{pkg_rel} passed test list mismatch"
        );

        println!(
            "{pkg_rel}: {} @test(s) passed with 0 failures and faro_rt_live_allocs() == 0",
            passed_tests.len()
        );
        total_tests += passed_tests.len();
    }

    assert!(
        total_tests >= 25,
        "expected >= 25 total @test functions across all 6 std packages, found {total_tests}"
    );
    println!("total std @tests passed with zero leaks: {total_tests}");
}

#[test]
fn std_core_compiles_zero_libc_freestanding() {
    let root = repo_root();
    let dir = TempTestDir::new("std_core_fs");

    let core_files = [
        "std/core/src/math.faro",
        "std/core/src/ascii.faro",
        "std/core/src/search.faro",
    ];

    let source_files: Vec<SourceFile> = core_files
        .iter()
        .map(|rel| {
            let abs = root.join(rel);
            SourceFile {
                name: (*rel).to_string(),
                content: fs::read_to_string(&abs).unwrap_or_else(|e| panic!("read {rel}: {e}")),
            }
        })
        .collect();

    let checked = check_workspace_detailed(&source_files);
    assert!(
        checked.diagnostics.is_empty(),
        "unexpected check diagnostics for std/core: {:?}",
        checked.diagnostics
    );

    let mir = lower_workspace(&checked).expect("lower_workspace std/core");
    let emitted = emit_c11(
        &mir,
        &CodegenOptions {
            emit_main: false,
            emit_tests: false,
            check_leaks: false,
            contract_mode: ContractMode::PubOnly,
            test_filter: None,
            freestanding: true,
            ..Default::default()
        },
    )
    .expect("emit_c11 freestanding for std/core");

    assert!(
        emitted
            .c_source
            .contains("#include \"faro_rt_freestanding.h\""),
        "expected freestanding runtime header include"
    );
    assert!(
        !emitted.c_source.contains("faro_rc_"),
        "std/core must not emit any RC instructions"
    );

    let c_path = dir.path.join("std_core_freestanding.c");
    let obj_path = dir.path.join("std_core_freestanding.o");
    fs::write(&c_path, &emitted.c_source).expect("write std_core_freestanding.c");

    let runtime_dir = root.join("crates/faro-c11/runtime");
    let cc = std::env::var("CC")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "cc".to_string());

    let compile_out = Command::new(&cc)
        .args([
            "-std=c11",
            "-ffreestanding",
            "-fno-builtin",
            "-Wall",
            "-Wextra",
            "-Werror",
        ])
        .arg("-I")
        .arg(&runtime_dir)
        .arg("-c")
        .arg(&c_path)
        .arg("-o")
        .arg(&obj_path)
        .output()
        .unwrap_or_else(|e| panic!("failed to invoke `{cc}`: {e}"));

    assert!(
        compile_out.status.success(),
        "freestanding compilation of std/core failed (status {:?}):\nstdout:\n{}\nstderr:\n{}",
        compile_out.status.code(),
        String::from_utf8_lossy(&compile_out.stdout),
        String::from_utf8_lossy(&compile_out.stderr)
    );
    assert!(
        obj_path.is_file(),
        "expected object file at {}",
        obj_path.display()
    );

    let nm_out = Command::new("nm")
        .arg("-u")
        .arg(&obj_path)
        .output()
        .expect("invoke nm -u on std_core_freestanding.o");
    assert!(
        nm_out.status.success(),
        "nm -u failed: {}",
        String::from_utf8_lossy(&nm_out.stderr)
    );
    let undefs = String::from_utf8_lossy(&nm_out.stdout);
    for forbidden in [
        "malloc", "free", "calloc", "realloc", "printf", "fprintf", "exit", "abort", "strlen",
        "memcmp", "memcpy", "faro_rc_",
    ] {
        assert!(
            !undefs.contains(forbidden),
            "unexpected undefined symbol `{forbidden}` in freestanding std/core object:\n{undefs}"
        );
    }
}

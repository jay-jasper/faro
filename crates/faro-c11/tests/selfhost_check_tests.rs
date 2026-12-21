use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use faro_c11::{compile_c11_exe, emit_c11, write_runtime_files, CcConfig, CodegenOptions};
use faro_check::{check_single_source, check_workspace_detailed, SourceFile};
use faro_mir::{lower_workspace, ContractMode};
use faro_pkg::resolve_project;
use faro_syntax::ast::ItemKind;

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempTestDir {
    path: PathBuf,
}

impl TempTestDir {
    fn new(label: &str) -> Self {
        let pid = std::process::id();
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("faro_selfhost_check_{label}_{pid}_{seq}"));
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

fn collect_faro_files(dir: &Path, out: &mut Vec<PathBuf>) {
    if !dir.exists() {
        return;
    }
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("read_dir {}: {e}", dir.display()))
        .map(|entry| entry.expect("dir entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_file() && path.extension().and_then(|s| s.to_str()) == Some("faro") {
            out.push(path);
        }
    }
}

fn extract_json_usize(line: &str, key: &str) -> usize {
    let pattern = format!("\"{key}\":");
    let start = line
        .find(&pattern)
        .unwrap_or_else(|| panic!("missing key `{key}` in JSON line: {line}"))
        + pattern.len();
    let rest = &line[start..];
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..end]
        .parse::<usize>()
        .unwrap_or_else(|e| panic!("invalid integer for `{key}` in `{line}`: {e}"))
}

fn extract_json_bool(line: &str, key: &str) -> bool {
    let pattern = format!("\"{key}\":");
    let start = line
        .find(&pattern)
        .unwrap_or_else(|| panic!("missing key `{key}` in JSON line: {line}"))
        + pattern.len();
    let rest = &line[start..];
    if rest.starts_with("true") {
        true
    } else if rest.starts_with("false") {
        false
    } else {
        panic!("invalid bool for `{key}` in `{line}`");
    }
}

#[test]
fn selfhost_faro_check_differential_verification_and_zero_leaks() {
    let root = repo_root();
    let manifest_path = root.join("selfhost/faro_check/faro.toml");
    let proj = resolve_project(&manifest_path).expect("resolve selfhost/faro_check/faro.toml");

    let src_paths = proj.all_src_files();
    assert!(
        !src_paths.is_empty(),
        "expected source files in selfhost/faro_check"
    );

    let source_files: Vec<SourceFile> = src_paths
        .iter()
        .map(|p| SourceFile {
            name: p.to_string_lossy().to_string(),
            content: fs::read_to_string(p).unwrap_or_else(|e| panic!("read {}: {e}", p.display())),
        })
        .collect();

    let checked = check_workspace_detailed(&source_files);
    assert!(
        checked.diagnostics.is_empty(),
        "unexpected check diagnostics for selfhost/faro_check: {:?}",
        checked.diagnostics
    );
    let mir = lower_workspace(&checked).expect("lower selfhost/faro_check");

    let emitted = emit_c11(
        &mir,
        &CodegenOptions {
            emit_main: true,
            emit_tests: false,
            check_leaks: true,
            contract_mode: ContractMode::PubOnly,
            ..Default::default()
        },
    )
    .expect("emit_c11 for selfhost/faro_check");

    let dir = TempTestDir::new("bin");
    write_runtime_files(&dir.path).expect("write_runtime_files");
    let c_path = dir.path.join("faro_check_selfhost.c");
    let exe_path = dir.path.join("faro_check_selfhost");
    fs::write(&c_path, &emitted.c_source).expect("write generated C");
    compile_c11_exe(&c_path, &exe_path, &pedantic_cc()).expect("compile faro_check_selfhost");

    // Collect all valid standalone .faro files:
    // - self-contained spec/examples/valid/*.faro
    // - all bench/phase0a/references/faro/*.faro
    // - all bench/phase0b/references/faro/*.faro
    let mut faro_files = Vec::new();
    for name in [
        "01_ledger_contract.faro",
        "02_view_lexer.faro",
        "05_systems_static_ffi.faro",
        "06_kernel_uart.faro",
        "08_ui_counter_view.faro",
        "09_verify_find.faro",
    ] {
        faro_files.push(root.join("spec/examples/valid").join(name));
    }
    collect_faro_files(&root.join("bench/phase0a/references/faro"), &mut faro_files);
    collect_faro_files(&root.join("bench/phase0b/references/faro"), &mut faro_files);
    faro_files.sort();
    faro_files.dedup();

    assert_eq!(
        faro_files.len(),
        51,
        "expected 51 standalone valid .faro files, found {}",
        faro_files.len()
    );

    let batch_out = Command::new(&exe_path)
        .arg("--batch")
        .args(&faro_files)
        .output()
        .expect("run faro_check_selfhost --batch");

    assert_eq!(
        batch_out.status.code(),
        Some(0),
        "faro_check_selfhost --batch failed (exit {:?}):\nstdout:\n{}\nstderr:\n{}",
        batch_out.status.code(),
        String::from_utf8_lossy(&batch_out.stdout),
        String::from_utf8_lossy(&batch_out.stderr)
    );
    let batch_stderr = String::from_utf8_lossy(&batch_out.stderr);
    assert!(
        !batch_stderr.contains("faro leak check failed"),
        "leak check triggered in batch run:\n{batch_stderr}"
    );

    let stdout_str = String::from_utf8(batch_out.stdout).expect("UTF-8 stdout from --batch");
    let lines: Vec<&str> = stdout_str.lines().collect();
    assert_eq!(lines.len(), faro_files.len());

    for (path, line) in faro_files.iter().zip(lines.iter()) {
        let rel = path
            .strip_prefix(&root)
            .unwrap_or(path)
            .to_string_lossy()
            .to_string();
        let src = fs::read_to_string(path).unwrap_or_else(|e| panic!("read {rel}: {e}"));

        let rust_check = check_single_source(&rel, &src);
        assert!(
            rust_check.diagnostics.is_empty(),
            "Rust faro_check failed on {rel}: {:?}",
            rust_check.diagnostics
        );

        let rust_parse = faro_syntax::parse_file(&rel, &src);
        let rust_items = rust_parse.file.items.len();
        let rust_fns = rust_parse
            .file
            .items
            .iter()
            .filter(|it| matches!(it.kind, ItemKind::Fn(_)))
            .count();
        let rust_structs = rust_parse
            .file
            .items
            .iter()
            .filter(|it| matches!(it.kind, ItemKind::Struct(_)))
            .count();
        let rust_enums = rust_parse
            .file
            .items
            .iter()
            .filter(|it| matches!(it.kind, ItemKind::Enum(_)))
            .count();
        let rust_caps = rust_parse
            .file
            .items
            .iter()
            .filter(|it| matches!(it.kind, ItemKind::Cap(_)))
            .count();

        assert!(
            extract_json_bool(line, "ok"),
            "selfhost checker reported error on {rel}: {line}"
        );
        assert_eq!(extract_json_usize(line, "items"), rust_items, "{rel}");
        assert_eq!(extract_json_usize(line, "fns"), rust_fns, "{rel}");
        assert_eq!(extract_json_usize(line, "structs"), rust_structs, "{rel}");
        assert_eq!(extract_json_usize(line, "enums"), rust_enums, "{rel}");
        assert_eq!(extract_json_usize(line, "caps"), rust_caps, "{rel}");
    }

    // Also verify single-file mode on selfhost/faro_check/src/checker.faro (self-check!)
    let self_checker = root.join("selfhost/faro_check/src/checker.faro");
    let single_run = Command::new(&exe_path)
        .arg(&self_checker)
        .output()
        .expect("run single-file self-check");
    assert_eq!(single_run.status.code(), Some(0));
    let single_line = String::from_utf8_lossy(&single_run.stdout);
    assert!(extract_json_bool(single_line.trim(), "ok"));
    assert!(!String::from_utf8_lossy(&single_run.stderr).contains("faro leak check failed"));

    // Invalid cases: duplicate fn, unknown cap, missing cap propagation, syntax error.
    // Verify BOTH Rust faro_check::check_single_source AND faro_check_selfhost reject all 4 with 0 leaks.
    let invalid_cases = [
        (
            "duplicate_fn.faro",
            "pub fn dup() -> i64 { return 1 }\npub fn dup() -> i64 { return 2 }\n",
            "E_DUPLICATE_DEF",
        ),
        (
            "unknown_cap.faro",
            "pub fn bad_cap() -> u64 uses [BogusCap] { return BogusCap.now() }\n",
            "E_UNKNOWN_CAP",
        ),
        (
            "missing_cap_prop.faro",
            "pub fn need_clock() -> u64 uses [Clock] { return Clock.now() }\npub fn caller() -> u64 { return need_clock() }\n",
            "E_MISSING_CAP",
        ),
        (
            "syntax_err.faro",
            "pub fn broken( { return 1 }\n",
            "E_SYNTAX",
        ),
    ];

    for (name, bad_src, expected_selfhost_code) in &invalid_cases {
        let rust_bad = check_single_source(name, bad_src);
        assert!(
            !rust_bad.diagnostics.is_empty(),
            "expected Rust faro_check to reject {name}"
        );

        let bad_path = dir.path.join(name);
        fs::write(&bad_path, bad_src).expect("write invalid snippet");
        let sh_bad = Command::new(&exe_path)
            .arg(&bad_path)
            .output()
            .unwrap_or_else(|e| panic!("run faro_check_selfhost on {name}: {e}"));
        assert_eq!(
            sh_bad.status.code(),
            Some(1),
            "expected exit 1 on {name}, got {:?}, stdout={}, stderr={}",
            sh_bad.status.code(),
            String::from_utf8_lossy(&sh_bad.stdout),
            String::from_utf8_lossy(&sh_bad.stderr)
        );
        let out_line = String::from_utf8_lossy(&sh_bad.stdout);
        assert!(
            out_line.trim().starts_with("{\"ok\":false,\"diags\":["),
            "expected error JSON for {name}, got: {out_line}"
        );
        assert!(
            out_line.contains(expected_selfhost_code),
            "expected {expected_selfhost_code} in {name}, got: {out_line}"
        );
        let err_stderr = String::from_utf8_lossy(&sh_bad.stderr);
        assert!(
            !err_stderr.contains("faro leak check failed"),
            "unexpected leak on {name}: {err_stderr}"
        );
    }

    // Usage errors -> exit 2
    let no_args = Command::new(&exe_path).output().expect("run no args");
    assert_eq!(no_args.status.code(), Some(2));
    let empty_batch = Command::new(&exe_path)
        .arg("--batch")
        .output()
        .expect("run empty --batch");
    assert_eq!(empty_batch.status.code(), Some(2));

    println!(
        "Verified 100% differential check parity across {} standalone .faro files (+ {} invalid cases) with 0 leaks",
        faro_files.len(),
        invalid_cases.len()
    );
}

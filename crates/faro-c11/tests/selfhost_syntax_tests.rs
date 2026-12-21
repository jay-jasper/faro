use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use faro_c11::{compile_c11_exe, emit_c11, write_runtime_files, CcConfig, CodegenOptions};
use faro_check::{check_workspace_detailed, SourceFile};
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
        let path = std::env::temp_dir().join(format!("faro_selfhost_syntax_{label}_{pid}_{seq}"));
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

fn collect_faro_files_recursive(dir: &Path, out: &mut Vec<PathBuf>) {
    if !dir.exists() {
        return;
    }
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("read_dir {}: {e}", dir.display()))
        .map(|entry| entry.expect("dir entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_faro_files_recursive(&path, out);
        } else if path.extension().and_then(|s| s.to_str()) == Some("faro") {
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
fn selfhost_faro_syntax_differential_verification_and_zero_leaks() {
    let root = repo_root();
    let manifest_path = root.join("selfhost/faro_syntax/faro.toml");
    let proj = resolve_project(&manifest_path).expect("resolve selfhost/faro_syntax/faro.toml");

    let src_paths = proj.all_src_files();
    assert!(
        !src_paths.is_empty(),
        "expected source files in selfhost/faro_syntax"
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
        "unexpected check diagnostics for selfhost/faro_syntax: {:?}",
        checked.diagnostics
    );
    let mir = lower_workspace(&checked).expect("lower selfhost/faro_syntax");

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
    .expect("emit_c11 for selfhost/faro_syntax");

    let dir = TempTestDir::new("bin");
    write_runtime_files(&dir.path).expect("write_runtime_files");
    let c_path = dir.path.join("faro_syntax_selfhost.c");
    let exe_path = dir.path.join("faro_syntax_selfhost");
    fs::write(&c_path, &emitted.c_source).expect("write generated C");
    compile_c11_exe(&c_path, &exe_path, &pedantic_cc()).expect("compile faro_syntax_selfhost");

    // Collect EVERY .faro file across all required repository directories
    let target_dirs = [
        "spec/examples/valid",
        "spec/std",
        "bench/phase0a/references/faro",
        "bench/phase0b/references/faro",
        "bench/phase0b/tests",
        "bench/audit_study/faro",
        "selfhost/faro_fmt",
        "selfhost/faro_diag",
        "selfhost/faro_syntax",
    ];
    let mut faro_files = Vec::new();
    for rel_dir in &target_dirs {
        collect_faro_files_recursive(&root.join(rel_dir), &mut faro_files);
    }
    faro_files.sort();
    faro_files.dedup();

    assert!(
        faro_files.len() >= 90,
        "expected at least 90 .faro files in corpus, found {}",
        faro_files.len()
    );

    // Run `--batch` across all 90+ files in one invocation to verify differential parity + zero leaks
    let batch_out = Command::new(&exe_path)
        .arg("--batch")
        .args(&faro_files)
        .output()
        .expect("run faro_syntax_selfhost --batch");

    assert_eq!(
        batch_out.status.code(),
        Some(0),
        "faro_syntax_selfhost --batch failed (exit {:?}):\nstdout:\n{}\nstderr:\n{}",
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
    assert_eq!(
        lines.len(),
        faro_files.len(),
        "batch output line count {} != file count {}",
        lines.len(),
        faro_files.len()
    );

    for (path, line) in faro_files.iter().zip(lines.iter()) {
        let rel = path
            .strip_prefix(&root)
            .unwrap_or(path)
            .to_string_lossy()
            .to_string();
        let src = fs::read_to_string(path).unwrap_or_else(|e| panic!("read {rel}: {e}"));

        let rust_lex = faro_syntax::lexer::lex(&rel, &src);
        assert!(
            rust_lex.diagnostics.is_empty(),
            "Rust lexer failed on {rel}: {:?}",
            rust_lex.diagnostics
        );
        let rust_parse = faro_syntax::parse_file(&rel, &src);
        assert!(
            rust_parse.diagnostics.is_empty(),
            "Rust parser failed on {rel}: {:?}",
            rust_parse.diagnostics
        );
        let rust_items = rust_parse.file.items.len();
        let rust_imports = rust_parse
            .file
            .items
            .iter()
            .filter(|it| matches!(it.kind, ItemKind::Use(_)))
            .count();
        let rust_tokens = rust_lex.tokens.len();

        assert!(
            extract_json_bool(line, "ok"),
            "selfhost parser reported error on {rel}: {line}"
        );
        let sh_items = extract_json_usize(line, "items");
        let sh_imports = extract_json_usize(line, "imports");
        let sh_tokens = extract_json_usize(line, "tokens");

        assert_eq!(
            sh_items, rust_items,
            "items mismatch on {rel}: selfhost={sh_items} vs rust={rust_items} (line={line})"
        );
        assert_eq!(
            sh_imports, rust_imports,
            "imports mismatch on {rel}: selfhost={sh_imports} vs rust={rust_imports} (line={line})"
        );
        assert_eq!(
            sh_tokens, rust_tokens,
            "tokens mismatch on {rel}: selfhost={sh_tokens} vs rust={rust_tokens} (line={line})"
        );
    }

    // Also test single-file mode & --lex-only mode on selfhost/faro_syntax/src/parser.faro (self-parsing)
    let self_parser = root.join("selfhost/faro_syntax/src/parser.faro");
    let self_src = fs::read_to_string(&self_parser).expect("read parser.faro");
    let self_rust = faro_syntax::parse_file("parser.faro", &self_src);
    let self_lex = faro_syntax::lexer::lex("parser.faro", &self_src);

    let single_run = Command::new(&exe_path)
        .arg(&self_parser)
        .output()
        .expect("run single-file self-parse");
    assert_eq!(single_run.status.code(), Some(0));
    let single_line = String::from_utf8_lossy(&single_run.stdout);
    assert!(extract_json_bool(single_line.trim(), "ok"));
    assert_eq!(
        extract_json_usize(single_line.trim(), "items"),
        self_rust.file.items.len()
    );
    assert_eq!(
        extract_json_usize(single_line.trim(), "tokens"),
        self_lex.tokens.len()
    );

    let lex_run = Command::new(&exe_path)
        .arg("--lex-only")
        .arg(&self_parser)
        .output()
        .expect("run --lex-only on parser.faro");
    assert_eq!(lex_run.status.code(), Some(0));
    let lex_line = String::from_utf8_lossy(&lex_run.stdout);
    assert!(extract_json_bool(lex_line.trim(), "ok"));
    assert_eq!(
        extract_json_usize(lex_line.trim(), "tokens"),
        self_lex.tokens.len()
    );

    // Invalid syntax differential tests
    let invalid_cases = [
        ("unclosed_brace.faro", "pub fn broken() {\n    let x = 1\n"),
        ("missing_fn_name.faro", "fn () { return 1 }\n"),
        ("bad_expr.faro", "fn f() { let x = + }\n"),
        ("unterminated_string.faro", "fn f() { let s = \"abc\n}\n"),
        ("unterminated_comment.faro", "/* foo"),
        ("rustism_ref_mut.faro", "fn f(x: &mut u64) { x = 1 }\n"),
    ];

    for (name, bad_src) in &invalid_cases {
        let rust_bad = faro_syntax::parse_file(name, bad_src);
        assert!(
            !rust_bad.diagnostics.is_empty(),
            "expected Rust parser to reject {name}"
        );

        let bad_path = dir.path.join(name);
        fs::write(&bad_path, bad_src).expect("write invalid snippet");
        let sh_bad = Command::new(&exe_path)
            .arg(&bad_path)
            .output()
            .unwrap_or_else(|e| panic!("run faro_syntax_selfhost on {name}: {e}"));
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
        let err_stderr = String::from_utf8_lossy(&sh_bad.stderr);
        assert!(
            !err_stderr.contains("faro leak check failed"),
            "unexpected leak on {name}: {err_stderr}"
        );
    }

    // Usage errors -> exit 2
    let no_args = Command::new(&exe_path).output().expect("run no args");
    assert_eq!(no_args.status.code(), Some(2));
    let bogus_flag = Command::new(&exe_path)
        .arg("--bogus")
        .arg(&self_parser)
        .output()
        .expect("run --bogus");
    assert_eq!(bogus_flag.status.code(), Some(2));
    let empty_batch = Command::new(&exe_path)
        .arg("--batch")
        .output()
        .expect("run empty --batch");
    assert_eq!(empty_batch.status.code(), Some(2));

    println!(
        "Verified 100% differential syntax parity across {} .faro files (+ {} invalid cases) with 0 leaks",
        faro_files.len(),
        invalid_cases.len()
    );
}

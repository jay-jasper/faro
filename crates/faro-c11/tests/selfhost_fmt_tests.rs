use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use faro_c11::{compile_c11_exe, emit_c11, write_runtime_files, CcConfig, CodegenOptions};
use faro_check::{check_workspace_detailed, SourceFile};
use faro_mir::{lower_workspace, ContractMode};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempTestDir {
    path: PathBuf,
}

impl TempTestDir {
    fn new(label: &str) -> Self {
        let pid = std::process::id();
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("faro_selfhost_fmt_{label}_{pid}_{seq}"));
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

/// Extract all `//...` line comments and `/* ... */` nested block comments outside
/// string and char literals in exact source order.
fn extract_comments(source: &str) -> Vec<String> {
    let mut comments = Vec::new();
    let bytes = source.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;

    while i < n {
        match bytes[i] {
            b'"' => {
                i += 1;
                while i < n && bytes[i] != b'\n' {
                    if bytes[i] == b'\\' && i + 1 < n && bytes[i + 1] != b'\n' {
                        let esc_len = source[i + 1..].chars().next().map_or(1, char::len_utf8);
                        i += 1 + esc_len;
                    } else if bytes[i] == b'"' {
                        i += 1;
                        break;
                    } else {
                        let ch_len = source[i..].chars().next().map_or(1, char::len_utf8);
                        i += ch_len;
                    }
                }
            }
            b'\'' => {
                if i + 3 < n
                    && bytes[i + 1] == b'\\'
                    && bytes[i + 2] != b'\n'
                    && bytes[i + 3] == b'\''
                {
                    i += 4;
                } else if let Some(ch) = source[i + 1..].chars().next() {
                    let after_ch = i + 1 + ch.len_utf8();
                    if ch != '\'' && ch != '\n' && after_ch < n && bytes[after_ch] == b'\'' {
                        i = after_ch + 1;
                    } else {
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }
            b'/' if i + 1 < n && bytes[i + 1] == b'/' => {
                let start = i;
                i += 2;
                while i < n && bytes[i] != b'\n' {
                    i += 1;
                }
                let mut end = i;
                if end > start && bytes[end - 1] == b'\r' {
                    end -= 1;
                }
                comments.push(source[start..end].to_string());
            }
            b'/' if i + 1 < n && bytes[i + 1] == b'*' => {
                let start = i;
                i += 2;
                let mut depth = 1usize;
                while i < n && depth > 0 {
                    if i + 1 < n && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                        depth += 1;
                        i += 2;
                    } else if i + 1 < n && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                        depth -= 1;
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                comments.push(source[start..i].to_string());
            }
            _ => {
                i += 1;
            }
        }
    }

    comments
}

#[test]
fn selfhost_faro_fmt_compiles_and_formats_corpus_and_itself_zero_leaks() {
    let root = repo_root();
    let main_rel = "selfhost/faro_fmt/src/main.faro";
    let main_path = root.join(main_rel);
    let main_src = fs::read_to_string(&main_path).expect("read selfhost/faro_fmt/src/main.faro");

    // 1. Check + lower selfhost/faro_fmt/src/main.faro
    let checked = check_workspace_detailed(&[SourceFile {
        name: main_rel.to_string(),
        content: main_src,
    }]);
    assert!(
        checked.diagnostics.is_empty(),
        "unexpected check diagnostics for {main_rel}: {:?}",
        checked.diagnostics
    );
    let mir = lower_workspace(&checked).expect("lower selfhost/faro_fmt");

    // 2. Emit C11 with leak checking enabled and compile to native binary `faro_fmt_selfhost`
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
    .expect("emit_c11 for selfhost/faro_fmt");

    let dir = TempTestDir::new("bin");
    write_runtime_files(&dir.path).expect("write_runtime_files");
    let c_path = dir.path.join("faro_fmt_selfhost.c");
    let exe_path = dir.path.join("faro_fmt_selfhost");
    fs::write(&c_path, &emitted.c_source).expect("write generated C");
    compile_c11_exe(&c_path, &exe_path, &pedantic_cc()).expect("compile faro_fmt_selfhost");

    // 3. Run `faro_fmt_selfhost --stdout` on representative corpus files and itself
    let target_files = [
        "spec/examples/valid/01_ledger_contract.faro",
        "spec/examples/valid/02_view_lexer.faro",
        "spec/examples/valid/05_systems_static_ffi.faro",
        "spec/examples/valid/06_kernel_uart.faro",
        "spec/examples/valid/09_verify_find.faro",
        "selfhost/faro_fmt/src/main.faro",
    ];

    for (idx, rel_path) in target_files.iter().enumerate() {
        let abs_path = root.join(rel_path);
        let original =
            fs::read_to_string(&abs_path).unwrap_or_else(|e| panic!("read {rel_path}: {e}"));

        // First formatting pass
        let run1 = Command::new(&exe_path)
            .arg("--stdout")
            .arg(&abs_path)
            .output()
            .unwrap_or_else(|e| panic!("run faro_fmt_selfhost on {rel_path}: {e}"));
        assert_eq!(
            run1.status.code(),
            Some(0),
            "first pass failed on {rel_path} (exit {:?}):\nstderr: {}",
            run1.status.code(),
            String::from_utf8_lossy(&run1.stderr)
        );
        let formatted1 = String::from_utf8(run1.stdout)
            .unwrap_or_else(|e| panic!("non-UTF8 stdout for {rel_path}: {e}"));

        // Second formatting pass -> strict idempotency
        let pass2_path = dir.path.join(format!("pass2_{idx}.faro"));
        fs::write(&pass2_path, &formatted1).expect("write pass2 temp file");
        let run2 = Command::new(&exe_path)
            .arg("--stdout")
            .arg(&pass2_path)
            .output()
            .unwrap_or_else(|e| panic!("run pass2 faro_fmt_selfhost on {rel_path}: {e}"));
        assert_eq!(
            run2.status.code(),
            Some(0),
            "second pass failed on {rel_path} (exit {:?}):\nstderr: {}",
            run2.status.code(),
            String::from_utf8_lossy(&run2.stderr)
        );
        let formatted2 = String::from_utf8(run2.stdout)
            .unwrap_or_else(|e| panic!("non-UTF8 pass2 stdout for {rel_path}: {e}"));
        assert_eq!(
            formatted2, formatted1,
            "selfhost formatter is not idempotent on {rel_path}"
        );

        // Syntax + type/cap check preservation
        let parsed = faro_syntax::parse_file(rel_path, &formatted1);
        assert!(
            parsed.diagnostics.is_empty(),
            "formatted {rel_path} failed parse_file: {:?}",
            parsed.diagnostics
        );
        let rechecked = check_workspace_detailed(&[SourceFile {
            name: (*rel_path).to_string(),
            content: formatted1.clone(),
        }]);
        assert!(
            rechecked.diagnostics.is_empty(),
            "formatted {rel_path} failed check_workspace_detailed: {:?}",
            rechecked.diagnostics
        );

        // Verbatim comment preservation
        assert_eq!(
            extract_comments(&formatted1),
            extract_comments(&original),
            "comments changed during selfhost formatting of {rel_path}"
        );

        if *rel_path == main_rel {
            assert_eq!(
                formatted1, original,
                "selfhost formatter diverged from Rust faro fmt on its own source"
            );
        }
    }

    // Empty and whitespace-only files format to "" with zero leaks
    for (idx, empty_input) in ["", "   \n\n\t  \n"].iter().enumerate() {
        let empty_path = dir.path.join(format!("empty_{idx}.faro"));
        fs::write(&empty_path, empty_input).expect("write empty temp file");
        let run_empty = Command::new(&exe_path)
            .arg("--stdout")
            .arg(&empty_path)
            .output()
            .expect("run faro_fmt_selfhost on empty file");
        assert_eq!(run_empty.status.code(), Some(0));
        assert_eq!(String::from_utf8_lossy(&run_empty.stdout), "");
    }

    // 4. Test `--check` (exit 1 on messy, exit 0 after in-place formatting) and invalid args (exit 2)
    let messy_path = dir.path.join("messy.faro");
    let messy_src = "\n\npub   fn   add ( a : i64 , b : i64 ) -> i64 {\nlet x=a+b   // keep comment\n/* nested /* block */ comment */\nreturn x\n}\n\n\n";
    fs::write(&messy_path, messy_src).expect("write messy temp file");

    let check_messy = Command::new(&exe_path)
        .arg("--check")
        .arg(&messy_path)
        .output()
        .expect("run --check on messy file");
    assert_eq!(
        check_messy.status.code(),
        Some(1),
        "expected --check on messy file to exit 1, got {:?}, stderr={}",
        check_messy.status.code(),
        String::from_utf8_lossy(&check_messy.stderr)
    );
    assert!(
        String::from_utf8_lossy(&check_messy.stderr).contains("would reformat:"),
        "expected 'would reformat:' in stderr, got: {}",
        String::from_utf8_lossy(&check_messy.stderr)
    );

    // Format in place
    let fmt_inplace = Command::new(&exe_path)
        .arg(&messy_path)
        .output()
        .expect("run in-place formatting");
    assert_eq!(
        fmt_inplace.status.code(),
        Some(0),
        "in-place format failed: stderr={}",
        String::from_utf8_lossy(&fmt_inplace.stderr)
    );

    // Check again -> exits 0 with zero leaks
    let check_clean = Command::new(&exe_path)
        .arg("--check")
        .arg(&messy_path)
        .output()
        .expect("run --check on formatted file");
    assert_eq!(
        check_clean.status.code(),
        Some(0),
        "expected --check on clean file to exit 0, got {:?}, stderr={}",
        check_clean.status.code(),
        String::from_utf8_lossy(&check_clean.stderr)
    );

    let formatted_messy = fs::read_to_string(&messy_path).expect("read formatted messy file");
    assert_eq!(
        formatted_messy,
        "pub fn add(a: i64, b: i64) -> i64 {\n    let x = a + b // keep comment\n    /* nested /* block */ comment */\n    return x\n}\n"
    );

    // Missing / invalid args -> exits 2
    let no_args = Command::new(&exe_path)
        .output()
        .expect("run with missing args");
    assert_eq!(no_args.status.code(), Some(2));

    let bad_flag = Command::new(&exe_path)
        .arg("--bogus")
        .arg(&messy_path)
        .output()
        .expect("run with invalid flag");
    assert_eq!(bad_flag.status.code(), Some(2));
}

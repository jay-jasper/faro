use faro_check::{check_workspace_detailed, SourceFile};
use faro_fmt::{format_source, FormatOptions};
use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .to_path_buf()
}

fn collect_faro_files_in_dir(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", dir.display()))
        .map(|entry| {
            entry
                .unwrap_or_else(|e| panic!("dir entry error: {e}"))
                .path()
        })
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_faro_files_in_dir(&path, out);
        } else if path.extension().and_then(|s| s.to_str()) == Some("faro") {
            out.push(path);
        }
    }
}

fn collect_faro_files_under(root: &Path, rel_dirs: &[&str]) -> Vec<String> {
    let mut files = Vec::new();
    for rel_dir in rel_dirs {
        collect_faro_files_in_dir(&root.join(rel_dir), &mut files);
    }
    let mut rel_paths: Vec<String> = files
        .into_iter()
        .map(|p| {
            p.strip_prefix(root)
                .expect("file under root")
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    rel_paths.sort();
    rel_paths.dedup();
    rel_paths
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
                let ch_len = source[i..].chars().next().map_or(1, char::len_utf8);
                i += ch_len;
            }
        }
    }

    comments
}

#[test]
fn formats_all_repo_faro_files_idempotently_and_preserves_parse_and_comments() {
    let root = repo_root();
    let corpus_dirs = [
        "spec/examples/valid",
        "spec/std",
        "bench/phase0a/references/faro",
        "bench/phase0b/references/faro",
        "bench/phase0b/tests",
        "bench/audit_study/faro",
    ];
    let files = collect_faro_files_under(&root, &corpus_dirs);
    assert!(
        files.len() >= 90,
        "expected at least 90 .faro files across corpus, found {}",
        files.len()
    );

    let opts = FormatOptions::default();
    for rel in &files {
        let src = fs::read_to_string(root.join(rel))
            .unwrap_or_else(|e| panic!("failed reading {rel}: {e}"));

        let r1 = format_source(rel, &src, &opts)
            .unwrap_or_else(|diags| panic!("format_source failed on {rel}: {diags:#?}"));

        let r2 = format_source(rel, &r1.formatted, &opts)
            .unwrap_or_else(|diags| panic!("second format_source failed on {rel}: {diags:#?}"));
        assert_eq!(
            r2.formatted, r1.formatted,
            "formatter is not idempotent on {rel}"
        );
        assert!(
            !r2.changed,
            "second format pass reported changed=true on {rel}"
        );

        let parsed = faro_syntax::parse_file(rel, &r1.formatted);
        assert!(
            parsed.diagnostics.is_empty(),
            "formatted output of {rel} produced parse diagnostics: {:#?}\n--- formatted ---\n{}",
            parsed.diagnostics,
            r1.formatted
        );

        let orig_comments = extract_comments(&src);
        let fmt_comments = extract_comments(&r1.formatted);
        assert_eq!(
            fmt_comments, orig_comments,
            "comment sequence mismatch after formatting {rel}"
        );
    }
}

#[test]
fn formatted_corpus_passes_full_faro_check_with_zero_diagnostics() {
    let root = repo_root();
    let opts = FormatOptions::default();

    let format_one = |rel: &str| -> SourceFile {
        let src = fs::read_to_string(root.join(rel))
            .unwrap_or_else(|e| panic!("failed reading {rel}: {e}"));
        let res = format_source(rel, &src, &opts)
            .unwrap_or_else(|diags| panic!("format_source failed on {rel}: {diags:#?}"));
        SourceFile {
            name: rel.to_string(),
            content: res.formatted,
        }
    };

    let check_single = |rel: &str| {
        let sf = format_one(rel);
        let checked = check_workspace_detailed(std::slice::from_ref(&sf));
        assert!(
            checked.diagnostics.is_empty(),
            "faro_check diagnostics after formatting {rel}: {:#?}\n--- formatted ---\n{}",
            checked.diagnostics,
            sf.content
        );
    };

    // 1. Self-contained spec/examples/valid files
    for name in [
        "01_ledger_contract.faro",
        "02_view_lexer.faro",
        "05_systems_static_ffi.faro",
        "06_kernel_uart.faro",
        "08_ui_counter_view.faro",
        "09_verify_find.faro",
    ] {
        check_single(&format!("spec/examples/valid/{name}"));
    }

    // 2. All 15 Phase 0a references
    let phase0a_files = collect_faro_files_under(&root, &["bench/phase0a/references/faro"]);
    assert_eq!(
        phase0a_files.len(),
        15,
        "expected 15 Phase 0a reference files"
    );
    for rel in &phase0a_files {
        check_single(rel);
    }

    // 3. All 30 Phase 0b (reference, test) pairs
    let phase0b_refs = collect_faro_files_under(&root, &["bench/phase0b/references/faro"]);
    assert_eq!(
        phase0b_refs.len(),
        30,
        "expected 30 Phase 0b reference files"
    );
    for ref_rel in &phase0b_refs {
        let stem = Path::new(ref_rel)
            .file_stem()
            .and_then(|s| s.to_str())
            .expect("phase0b file stem");
        let test_rel = format!("bench/phase0b/tests/{stem}_test.faro");
        let pair = [format_one(ref_rel), format_one(&test_rel)];
        let checked = check_workspace_detailed(&pair);
        assert!(
            checked.diagnostics.is_empty(),
            "faro_check diagnostics after formatting Phase 0b pair {stem}: {:#?}\n--- ref ---\n{}\n--- test ---\n{}",
            checked.diagnostics,
            pair[0].content,
            pair[1].content
        );
    }

    // 4. All 4 Human Audit modules
    let audit_files = collect_faro_files_under(&root, &["bench/audit_study/faro"]);
    assert_eq!(audit_files.len(), 4, "expected 4 Human Audit modules");
    for rel in &audit_files {
        check_single(rel);
    }
}

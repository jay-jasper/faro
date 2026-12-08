use faro_syntax::{parse_file, parse_file_with_verified_patches};
use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn collect_faro_files(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("faro"))
        .collect();
    out.sort();
    out
}

#[test]
fn parses_all_valid_spec_examples_with_zero_diagnostics() {
    let dir = repo_root().join("spec/examples/valid");
    let files = collect_faro_files(&dir);
    assert!(files.len() >= 10, "expected >= 10 valid examples");
    for path in files {
        let src = fs::read_to_string(&path).unwrap();
        let name = path.file_name().unwrap().to_string_lossy();
        let res = parse_file(&name, &src);
        assert!(
            res.diagnostics.is_empty(),
            "unexpected diagnostics in {name}: {:#?}",
            res.diagnostics
        );
        assert!(!res.file.items.is_empty(), "{name} parsed zero items");
    }
}

#[test]
fn parses_phase0a_prelude_with_zero_diagnostics() {
    let path = repo_root().join("spec/std/phase0a_prelude.faro");
    let src = fs::read_to_string(&path).unwrap();
    let res = parse_file("phase0a_prelude.faro", &src);
    assert!(
        res.diagnostics.is_empty(),
        "unexpected diagnostics in phase0a_prelude.faro: {:#?}",
        res.diagnostics
    );
    assert!(res.file.items.len() >= 20);
}

#[test]
fn parses_all_faro_blocks_in_ai_primer() {
    let path = repo_root().join("spec/ai-primer.md");
    let md = fs::read_to_string(&path).unwrap();
    let mut blocks = Vec::new();
    let mut in_faro = false;
    let mut buf = String::new();
    for line in md.lines() {
        if !in_faro && line.trim_end() == "```faro" {
            in_faro = true;
            buf.clear();
        } else if in_faro && line.trim_end() == "```" {
            in_faro = false;
            blocks.push(buf.clone());
        } else if in_faro {
            buf.push_str(line);
            buf.push('\n');
        }
    }
    assert!(!blocks.is_empty(), "expected at least one ```faro block");
    for (idx, code) in blocks.iter().enumerate() {
        let name = format!("ai-primer-block-{idx}.faro");
        let res = parse_file(&name, code);
        assert!(
            res.diagnostics.is_empty(),
            "unexpected diagnostics in {name}: {:#?}",
            res.diagnostics
        );
        assert!(
            !res.file.items.is_empty(),
            "{name} parsed zero items in ai-primer.md"
        );
    }
}

#[test]
fn rejects_all_invalid_rustism_examples_with_dedicated_codes() {
    let dir = repo_root().join("spec/examples/invalid");
    let expected = [
        (
            "01_rust_ref_borrow.faro",
            "E_RUSTISM_REF_BORROW",
            false,
            true,
        ),
        (
            "02_rust_brace_struct.faro",
            "E_RUSTISM_BRACE_STRUCT",
            true,
            false,
        ),
        ("03_rust_turbofish.faro", "E_RUSTISM_TURBOFISH", false, true),
        ("04_rust_async_fn.faro", "E_RUSTISM_ASYNC_FN", true, false),
    ];
    let files = collect_faro_files(&dir);
    let actual_names: Vec<String> = files
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    let expected_names: Vec<&str> = expected.iter().map(|(file, _, _, _)| *file).collect();
    assert_eq!(
        actual_names, expected_names,
        "invalid corpus files must match expected test table"
    );

    for (file, expected_code, expected_verified, expected_blocked) in expected {
        let path = dir.join(file);
        let src = fs::read_to_string(&path).unwrap();
        let res = parse_file_with_verified_patches(file, &src);
        let diag = res
            .diagnostics
            .iter()
            .find(|d| d.code == expected_code)
            .unwrap_or_else(|| {
                panic!(
                    "expected {expected_code} for {file}, got: {:#?}",
                    res.diagnostics
                )
            });
        assert!(
            !diag.verified_patches.is_empty(),
            "expected non-empty verified_patches for {file} ({expected_code})"
        );
        let patch = &diag.verified_patches[0];
        assert_eq!(
            patch.verified, expected_verified,
            "unexpected verified flag for {file} ({expected_code}): {patch:#?}"
        );
        assert_eq!(
            patch.blocked_by.is_some(),
            expected_blocked,
            "unexpected blocked_by for {file} ({expected_code}): {patch:#?}"
        );
    }
}

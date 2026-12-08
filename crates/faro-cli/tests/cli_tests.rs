use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn faro_bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_faro"))
}

#[test]
fn check_syntax_only_json_succeeds_on_all_valid_syntax_examples() {
    let valid_dir = repo_root().join("spec/examples/valid");
    let out = faro_bin()
        .args([
            "check",
            "--syntax-only",
            "--json",
            valid_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(
        stdout.starts_with(r#"{"ok":true,"elapsed_ms":"#),
        "{stdout}"
    );
    assert!(
        stdout.trim_end().ends_with(r#","diagnostics":[]}"#),
        "{stdout}"
    );
}

#[test]
fn full_check_json_succeeds_on_self_contained_spec_files_under_50ms() {
    for rel in [
        "spec/examples/valid/01_ledger_contract.faro",
        "spec/examples/valid/02_view_lexer.faro",
        "spec/examples/valid/05_systems_static_ffi.faro",
        "spec/examples/valid/06_kernel_uart.faro",
        "spec/examples/valid/08_ui_counter_view.faro",
        "spec/examples/valid/09_verify_find.faro",
    ] {
        let path = repo_root().join(rel);
        let out = faro_bin()
            .args(["check", "--json", path.to_str().unwrap()])
            .output()
            .unwrap();
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert_eq!(
            out.status.code(),
            Some(0),
            "full check failed on {rel}: {stdout}"
        );
        let ms_str = stdout
            .split(r#""elapsed_ms":"#)
            .nth(1)
            .unwrap()
            .split(',')
            .next()
            .unwrap();
        let ms: u64 = ms_str.parse().unwrap();
        assert!(
            ms < 50,
            "expected full single-file check < 50ms on {rel}, got {ms}ms"
        );
    }
}

#[test]
fn full_check_json_reports_value_form_and_type_errors_with_exit_1() {
    let tmp = std::env::temp_dir().join(format!(
        "faro_cli_type_err_test_{}.faro",
        std::process::id()
    ));
    fs::write(
        &tmp,
        "pub struct BadCache { key: str }\npub fn bad(x: u32) -> u64 { return x }\n",
    )
    .unwrap();
    let out = faro_bin()
        .args(["check", "--json", tmp.to_str().unwrap()])
        .output()
        .unwrap();
    let _ = fs::remove_file(&tmp);
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains(r#""ok":false"#), "{stdout}");
    assert!(
        stdout.contains(r#""code":"E_VIEW_IN_NON_VIEW""#),
        "{stdout}"
    );
    assert!(stdout.contains(r#""code":"E_TYPE_MISMATCH""#), "{stdout}");
}

#[test]
fn check_json_reports_rustism_with_verified_patch_and_exit_1() {
    let invalid = repo_root().join("spec/examples/invalid/02_rust_brace_struct.faro");
    let out = faro_bin()
        .args(["check", "--json", invalid.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains(r#""ok":false"#), "{stdout}");
    assert!(
        stdout.contains(r#""code":"E_RUSTISM_BRACE_STRUCT""#),
        "{stdout}"
    );
    assert!(stdout.contains(r#""verified":true"#), "{stdout}");
}

#[test]
fn spec_ai_prints_embedded_primer() {
    let out = faro_bin().args(["spec", "--ai"]).output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains("# Faro Language Primer"));
    assert!(stdout.contains("Rust \"False Friends\""));
}

#[test]
fn check_returns_exit_2_on_missing_path() {
    let out = faro_bin()
        .args(["check", "--json", "/nonexistent/does_not_exist.faro"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn help_writes_usage_to_stdout_and_errors_write_to_stderr() {
    for flag in ["--help", "-h"] {
        let help = faro_bin().arg(flag).output().unwrap();
        assert_eq!(help.status.code(), Some(0));
        assert!(String::from_utf8(help.stdout).unwrap().contains("Usage:"));
        assert!(help.stderr.is_empty());
    }

    let bad = faro_bin().args(["unknown-cmd"]).output().unwrap();
    assert_eq!(bad.status.code(), Some(2));
    assert!(bad.stdout.is_empty());
    assert!(String::from_utf8(bad.stderr).unwrap().contains("Usage:"));
}

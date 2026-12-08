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
fn check_json_succeeds_on_valid_corpus_and_meets_latency_budget() {
    let valid_dir = repo_root().join("spec/examples/valid");
    let out = faro_bin()
        .args(["check", "--json", valid_dir.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.starts_with(r#"{"ok":true,"elapsed_ms":"#), "{stdout}");
    assert!(stdout.ends_with(r#","diagnostics":[]}"#) || stdout.trim_end().ends_with(r#","diagnostics":[]}"#), "{stdout}");

    // Single-file latency check (< 50ms target)
    let single = repo_root().join("spec/examples/valid/06_kernel_uart.faro");
    let out_single = faro_bin()
        .args(["check", "--json", single.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(out_single.status.code(), Some(0));
    let s = String::from_utf8(out_single.stdout).unwrap();
    let ms_str = s
        .split(r#""elapsed_ms":"#)
        .nth(1)
        .unwrap()
        .split(',')
        .next()
        .unwrap();
    let ms: u64 = ms_str.parse().unwrap();
    assert!(ms < 50, "expected single-file check < 50ms, got {ms}ms");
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
    assert!(stdout.contains(r#""code":"E_RUSTISM_BRACE_STRUCT""#), "{stdout}");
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

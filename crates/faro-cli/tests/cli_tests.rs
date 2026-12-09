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
        .args([
            "check",
            "--syntax-only",
            "--json",
            invalid.to_str().unwrap(),
        ])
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
fn full_check_json_verifies_rustism_patches_against_workspace() {
    let tmp =
        std::env::temp_dir().join(format!("faro_cli_rustism_full_{}.faro", std::process::id()));
    fs::write(
        &tmp,
        "pub struct Account { id: u64, balance: u64 }\npub fn ok() -> Account {\n    return Account { id: 1, balance: 0 }\n}\n",
    )
    .unwrap();
    let out = faro_bin()
        .args(["check", "--json", tmp.to_str().unwrap()])
        .output()
        .unwrap();
    let _ = fs::remove_file(&tmp);
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(
        stdout.contains(r#""code":"E_RUSTISM_BRACE_STRUCT""#),
        "{stdout}"
    );
    assert!(stdout.contains(r#""verified":true"#), "{stdout}");

    // When fixing the syntax error still leaves an undefined type, full check marks verified:false.
    let invalid = repo_root().join("spec/examples/invalid/02_rust_brace_struct.faro");
    let blocked = faro_bin()
        .args(["check", "--json", invalid.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(blocked.status.code(), Some(1));
    let blocked_stdout = String::from_utf8(blocked.stdout).unwrap();
    assert!(
        blocked_stdout.contains(r#""code":"E_RUSTISM_BRACE_STRUCT""#),
        "{blocked_stdout}"
    );
    assert!(
        blocked_stdout.contains(r#""verified":false"#),
        "{blocked_stdout}"
    );
    assert!(
        blocked_stdout.contains(r#""blocked_by":"#),
        "{blocked_stdout}"
    );
    assert!(
        blocked_stdout.contains("E_UNKNOWN_TYPE"),
        "{blocked_stdout}"
    );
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

    let bogus = faro_bin().args(["check", "--bogus"]).output().unwrap();
    assert_eq!(bogus.status.code(), Some(2));
    assert!(bogus.stdout.is_empty());
    assert!(String::from_utf8(bogus.stderr).unwrap().contains("Usage:"));
}

#[test]
fn full_check_json_reports_cap_missing_and_use_after_move_with_verified_patches() {
    let tmp = std::env::temp_dir().join(format!(
        "faro_cli_full_check_err_{}.faro",
        std::process::id()
    ));
    fs::write(
        &tmp,
        "pub fn inc(inout x: u64) { x = x + 1 }\npub fn bad() {\n    let mut n: u64 = 0\n    inc(n)\n}\n",
    )
    .unwrap();
    let out = faro_bin()
        .args(["check", "--json", tmp.to_str().unwrap()])
        .output()
        .unwrap();
    let _ = fs::remove_file(&tmp);
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains(r#""code":"E_MISSING_INOUT""#), "{stdout}");
    assert!(stdout.contains(r#""verified":true"#), "{stdout}");

    let tmp_cap_uam =
        std::env::temp_dir().join(format!("faro_cli_cap_uam_err_{}.faro", std::process::id()));
    fs::write(
        &tmp_cap_uam,
        "pub fn take_vec(take v: Vec<u64>) -> usize { return v.len() }\npub fn bad() -> usize {\n    let v: Vec<u64> = Vec.new()\n    let a = take_vec(v)\n    return a + v.len()\n}\n",
    )
    .unwrap();
    let out2 = faro_bin()
        .args(["check", "--json", tmp_cap_uam.to_str().unwrap()])
        .output()
        .unwrap();
    let _ = fs::remove_file(&tmp_cap_uam);
    assert_eq!(out2.status.code(), Some(1));
    let stdout2 = String::from_utf8(out2.stdout).unwrap();
    assert!(stdout2.contains(r#""code":"E_CAP_MISSING""#), "{stdout2}");
    assert!(
        stdout2.contains(r#""code":"E_USE_AFTER_MOVE""#),
        "{stdout2}"
    );
}

#[test]
fn check_types_only_runs_syntax_and_types_but_skips_capability_checks() {
    let tmp = std::env::temp_dir().join(format!("faro_cli_types_only_{}.faro", std::process::id()));
    fs::write(&tmp, "pub fn tick() -> u64 { return Clock.now() }\n").unwrap();

    // Under --types-only, missing `uses [Clock]` is not reported.
    let types_only = faro_bin()
        .args(["check", "--types-only", "--json", tmp.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(
        types_only.status.code(),
        Some(0),
        "stdout: {}",
        String::from_utf8_lossy(&types_only.stdout)
    );
    assert!(String::from_utf8(types_only.stdout)
        .unwrap()
        .contains(r#""ok":true"#));

    // Under full check, missing `uses [Clock]` is reported as E_CAP_MISSING.
    let full = faro_bin()
        .args(["check", "--json", tmp.to_str().unwrap()])
        .output()
        .unwrap();
    let _ = fs::remove_file(&tmp);
    assert_eq!(full.status.code(), Some(1));
    let full_stdout = String::from_utf8(full.stdout).unwrap();
    assert!(
        full_stdout.contains(r#""code":"E_CAP_MISSING""#),
        "{full_stdout}"
    );
    assert!(full_stdout.contains(r#""verified":true"#), "{full_stdout}");

    // Combining --syntax-only and --types-only is rejected with exit 2.
    let combo = faro_bin()
        .args(["check", "--syntax-only", "--types-only", "unused.faro"])
        .output()
        .unwrap();
    assert_eq!(combo.status.code(), Some(2));
    assert!(combo.stdout.is_empty());
    assert!(String::from_utf8(combo.stderr).unwrap().contains("Usage:"));
}

#[test]
fn check_directory_workspace_is_deterministic_across_files() {
    let dir = std::env::temp_dir().join(format!("faro_cli_ws_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("b_app.faro"),
        "pub fn run() -> u64 uses [Clock] { return read_time() }\n",
    )
    .unwrap();
    fs::write(
        dir.join("a_helper.faro"),
        "fn tick() -> u64 { return Clock.now() }\npub fn read_time() -> u64 uses [Clock] { return tick() }\n",
    )
    .unwrap();

    let out1 = faro_bin()
        .args(["check", "--json", dir.to_str().unwrap()])
        .output()
        .unwrap();
    let out2 = faro_bin()
        .args(["check", "--json", dir.to_str().unwrap()])
        .output()
        .unwrap();
    let helper_path = dir.join("a_helper.faro");
    let overlap = faro_bin()
        .args([
            "check",
            "--json",
            dir.to_str().unwrap(),
            helper_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);

    assert_eq!(out1.status.code(), Some(0));
    assert_eq!(out2.status.code(), Some(0));
    assert_eq!(
        overlap.status.code(),
        Some(0),
        "stdout: {}",
        String::from_utf8_lossy(&overlap.stdout)
    );
    let s1 = String::from_utf8(out1.stdout).unwrap();
    let s2 = String::from_utf8(out2.stdout).unwrap();
    let s_overlap = String::from_utf8(overlap.stdout).unwrap();
    assert!(s1.contains(r#""ok":true"#), "{s1}");
    assert!(s1.contains(r#""diagnostics":[]}"#), "{s1}");
    assert!(s2.contains(r#""ok":true"#), "{s2}");
    assert!(s2.contains(r#""diagnostics":[]}"#), "{s2}");
    assert!(s_overlap.contains(r#""ok":true"#), "{s_overlap}");
    assert!(s_overlap.contains(r#""diagnostics":[]}"#), "{s_overlap}");
}

#[test]
fn full_check_json_reports_bare_metal_kmain_blocked_by_cap_missing() {
    let dir = std::env::temp_dir().join(format!("faro_cli_kmain_blocked_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("console.faro"),
        "pub fn console_log(n: u64) -> String { return String.fmt(\"{}\", [n.to_string()]) }\n",
    )
    .unwrap();
    fs::write(
        dir.join("main.faro"),
        "@export(\"C\")\npub fn kmain() -> Never uses [Hardware] {\n    let s = console_log(1)\n    while true {}\n}\n",
    )
    .unwrap();

    let out = faro_bin()
        .args(["check", "--json", dir.to_str().unwrap()])
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);

    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains(r#""code":"E_CAP_MISSING""#), "{stdout}");
    assert!(stdout.contains(r#""verified":false"#), "{stdout}");
    let blocked_segment = stdout.split(r#""blocked_by":""#).nth(1).unwrap_or("");
    let blocked_msg = blocked_segment.split('"').next().unwrap_or("");
    assert!(
        blocked_msg.contains("E_CAP_MISSING") && blocked_msg.contains("main.faro"),
        "expected blocked_by citing E_CAP_MISSING in main.faro, got: {stdout}"
    );
}

#[test]
fn full_check_json_accepts_store_handle_graph_program_under_50ms() {
    let tmp = std::env::temp_dir().join(format!(
        "faro_cli_store_handle_graph_{}.faro",
        std::process::id()
    ));
    fs::write(
        &tmp,
        r#"pub struct GraphNode {
    pub weight: u64,
    pub neighbors: Vec<Handle<GraphNode>>,
}

pub fn add_node(inout store: Store<GraphNode>, weight: u64) -> Handle<GraphNode> uses [Alloc] {
    let empty: Vec<Handle<GraphNode>> = Vec.new()
    return store.insert(GraphNode(weight: weight, neighbors: empty))
}

pub fn total_neighbor_weight(store: Store<GraphNode>, h: Handle<GraphNode>) -> u64 {
    return match store.get(h) {
        None => 0,
        Some(node) => {
            let mut sum: u64 = 0
            for nh in node.neighbors {
                sum = sum + match store.get(nh) {
                    Some(n) => n.weight,
                    None => 0,
                }
            }
            sum
        }
    }
}
"#,
    )
    .unwrap();
    let out = faro_bin()
        .args(["check", "--json", tmp.to_str().unwrap()])
        .output()
        .unwrap();
    let _ = fs::remove_file(&tmp);
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert!(
        stdout.starts_with(r#"{"ok":true,"elapsed_ms":"#),
        "{stdout}"
    );
    let ms: u64 = stdout
        .split(r#""elapsed_ms":"#)
        .nth(1)
        .unwrap()
        .split(',')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(ms < 50, "expected graph check < 50ms, got {ms}ms");
}

#[test]
fn audit_text_on_ledger_contract_shows_contracts_and_omits_impl_body() {
    let path = repo_root().join("spec/examples/valid/01_ledger_contract.faro");
    let out = faro_bin()
        .args(["audit", path.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.stderr.is_empty());
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains("struct Account"), "{stdout}");
    assert!(stdout.contains("LedgerErr.Frozen"), "{stdout}");
    assert!(stdout.contains("LedgerErr.Insufficient"), "{stdout}");
    assert!(stdout.contains("contract"), "{stdout}");
    assert!(!stdout.contains("Clock.now()"), "{stdout}");
}

#[test]
fn audit_json_on_kernel_uart_emits_unsafe_and_hardware_map_summary() {
    let path = repo_root().join("spec/examples/valid/06_kernel_uart.faro");
    let out = faro_bin()
        .args(["audit", "--json", path.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.stderr.is_empty());
    let stdout = String::from_utf8(out.stdout).unwrap();
    let trimmed = stdout.trim_end();
    assert!(
        trimmed.starts_with(r#"{"ok":true,"elapsed_ms":"#),
        "{stdout}"
    );
    assert!(trimmed.contains(r#""diagnostics":[]"#), "{stdout}");
    assert!(trimmed.contains(r#""modules":[{"#), "{stdout}");
    assert!(trimmed.ends_with("]}"), "{stdout}");
    assert!(trimmed.contains(r#""kind":"hardware_map""#), "{stdout}");
    assert!(trimmed.contains(r#""kind":"unsafe_block""#), "{stdout}");
    assert!(trimmed.contains("Hardware.map(0x1000_0000)"), "{stdout}");
    assert!(trimmed.contains("Ns16550"), "{stdout}");
}

#[test]
fn audit_directory_workspace_handles_show_private_and_with_bindings() {
    let dir = std::env::temp_dir().join(format!("faro_cli_audit_ws_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("a_cap.faro"),
        r#"pub cap Logger {
    fn log(inout self, msg: str)
}

pub struct MemLog {
    pub count: u64,
}

impl Logger for MemLog {
    fn log(inout self, msg: str) {
        self.count = self.count + 1
    }
}
"#,
    )
    .unwrap();
    fs::write(
        dir.join("b_service.faro"),
        r#"fn secret_tick() -> u64 {
    return Clock.now()
}

pub fn run_step() -> u64 uses [Clock] {
    let mut logger = MemLog(count: 0)
    with { Logger: inout logger } {
        Logger.log("step")
    }
    return secret_tick()
}
"#,
    )
    .unwrap();

    let default_out = faro_bin()
        .args(["audit", dir.to_str().unwrap()])
        .output()
        .unwrap();
    let show_private_out = faro_bin()
        .args(["audit", "--show-private", dir.to_str().unwrap()])
        .output()
        .unwrap();
    let service_file = dir.join("b_service.faro");
    let overlap_out = faro_bin()
        .args([
            "audit",
            dir.to_str().unwrap(),
            service_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);

    assert_eq!(
        default_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&default_out.stderr)
    );
    assert_eq!(
        show_private_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&show_private_out.stderr)
    );
    assert_eq!(
        overlap_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&overlap_out.stderr)
    );

    let default_text = String::from_utf8(default_out.stdout).unwrap();
    let expanded_text = String::from_utf8(show_private_out.stdout).unwrap();
    let overlap_text = String::from_utf8(overlap_out.stdout).unwrap();

    assert_eq!(default_text, overlap_text);
    assert!(
        default_text.contains("private fns: 1 (use --show-private to expand)"),
        "{default_text}"
    );
    assert!(!default_text.contains("secret_tick"), "{default_text}");
    assert!(
        default_text.contains("cap bindings (with):"),
        "{default_text}"
    );
    assert!(
        default_text.contains("Logger -> inout MemLog"),
        "{default_text}"
    );

    assert!(
        !expanded_text.contains("use --show-private to expand"),
        "{expanded_text}"
    );
    assert!(expanded_text.contains("fn secret_tick"), "{expanded_text}");
    assert!(expanded_text.contains("uses [Clock]"), "{expanded_text}");
    assert!(
        expanded_text.contains("cap bindings (with):"),
        "{expanded_text}"
    );
}

#[test]
fn audit_reports_invalid_file_with_exit_1_in_text_and_json() {
    let tmp = std::env::temp_dir().join(format!("faro_cli_audit_err_{}.faro", std::process::id()));
    fs::write(&tmp, "pub fn bad() -> u64 { return Clock.now() }\n").unwrap();

    let text_out = faro_bin()
        .args(["audit", tmp.to_str().unwrap()])
        .output()
        .unwrap();
    let json_out = faro_bin()
        .args(["audit", "--json", tmp.to_str().unwrap()])
        .output()
        .unwrap();
    let _ = fs::remove_file(&tmp);

    assert_eq!(text_out.status.code(), Some(1));
    assert!(text_out.stdout.is_empty());
    let text_stderr = String::from_utf8(text_out.stderr).unwrap();
    assert!(text_stderr.contains("E_CAP_MISSING"), "{text_stderr}");

    assert_eq!(json_out.status.code(), Some(1));
    assert!(json_out.stderr.is_empty());
    let json_stdout = String::from_utf8(json_out.stdout).unwrap();
    assert!(json_stdout.contains(r#""ok":false"#), "{json_stdout}");
    assert!(json_stdout.contains(r#""diagnostics":[{"#), "{json_stdout}");
    assert!(json_stdout.contains("E_CAP_MISSING"), "{json_stdout}");
}

#[test]
fn audit_returns_exit_2_and_usage_on_bad_flags_missing_paths_or_no_paths() {
    let bogus = faro_bin().args(["audit", "--bogus"]).output().unwrap();
    assert_eq!(bogus.status.code(), Some(2));
    assert!(bogus.stdout.is_empty());
    let bogus_err = String::from_utf8(bogus.stderr).unwrap();
    assert!(bogus_err.contains("Usage:"), "{bogus_err}");
    assert!(bogus_err.contains("faro audit"), "{bogus_err}");

    let no_paths = faro_bin().args(["audit"]).output().unwrap();
    assert_eq!(no_paths.status.code(), Some(2));
    assert!(no_paths.stdout.is_empty());
    let no_paths_err = String::from_utf8(no_paths.stderr).unwrap();
    assert!(no_paths_err.contains("Usage:"), "{no_paths_err}");

    let missing = faro_bin()
        .args(["audit", "/nonexistent/does_not_exist.faro"])
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(2));
    assert!(missing.stdout.is_empty());
    let missing_err = String::from_utf8(missing.stderr).unwrap();
    assert!(missing_err.contains("Usage:"), "{missing_err}");
}

use faro_mcp::{parse_json, Json};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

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

static MCP_TEMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

struct McpTempDir {
    path: PathBuf,
}

impl McpTempDir {
    fn new(prefix: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = MCP_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "faro_cli_mcp_{prefix}_{}_{}_{}",
            std::process::id(),
            nanos,
            seq
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn write(&self, rel: &str, content: &str) -> PathBuf {
        let full = self.path.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::write(&full, content).expect("write test file");
        full
    }
}

impl Drop for McpTempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn create_mcp_sample_workspace(prefix: &str) -> McpTempDir {
    let tmp = McpTempDir::new(prefix);
    tmp.write(
        "ledger.faro",
        r#"pub struct Account {
    pub balance: u64,
    invariant balance >= 0
}

impl Account {
    pub fn debit(inout self, amount: u64) uses [Clock]
    contract {
        require amount > 0 && self.balance >= amount
        ensure self.balance <= old(self.balance)
    }
    {
        let _t = Clock.now()
        self.balance = self.balance - amount
    }
}
"#,
    );
    tmp.write(
        "service.faro",
        r#"fn apply_fee(inout acc: Account) {
    acc.debit(10)
}

pub fn settle(inout acc: Account) uses [Clock]
contract {
    require acc.balance >= 10
    ensure acc.balance < old(acc.balance)
}
{
    apply_fee(inout acc)
}
"#,
    );
    tmp.write(
        "broken.faro",
        "pub fn broken_tick() -> u64 {\n    return Clock.now()\n}\n",
    );
    tmp
}

fn run_mcp_subprocess(
    args: &[&str],
    cwd: Option<&Path>,
    requests: &[&str],
) -> (Option<i32>, Vec<Json>, String) {
    let mut cmd = faro_bin();
    cmd.arg("mcp")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let mut child = cmd.spawn().expect("spawn faro mcp");
    let payload = format!("{}\n", requests.join("\n"));
    let mut stdin = child.stdin.take().expect("piped stdin");
    let output = std::thread::scope(|s| {
        s.spawn(move || {
            stdin.write_all(payload.as_bytes()).expect("write stdin");
            stdin.flush().expect("flush stdin");
            drop(stdin);
        });
        child.wait_with_output().expect("wait for faro mcp")
    });
    let stdout = String::from_utf8(output.stdout).expect("valid UTF-8 stdout");
    let stderr = String::from_utf8(output.stderr).expect("valid UTF-8 stderr");
    let responses = stdout
        .lines()
        .map(|line| parse_json(line).expect("response line must be valid JSON"))
        .collect();
    (output.status.code(), responses, stderr)
}

fn assert_mcp_tool_ok(resp: &Json, expected_id: i64) -> Json {
    assert_eq!(resp.get("jsonrpc").and_then(Json::as_str), Some("2.0"));
    assert_eq!(resp.get("id").and_then(Json::as_i64), Some(expected_id));
    let res = resp.get("result").expect("expected tool result");
    assert_eq!(res.get("isError").and_then(Json::as_bool), Some(false));
    let content = res.get("content").and_then(Json::as_array).unwrap();
    assert_eq!(content.len(), 1);
    assert_eq!(content[0].get("type").and_then(Json::as_str), Some("text"));
    let text = content[0].get("text").and_then(Json::as_str).unwrap();
    let parsed_text = parse_json(text).expect("content[0].text is valid JSON");
    let structured = res
        .get("structuredContent")
        .expect("expected structuredContent");
    assert_eq!(&parsed_text, structured);
    structured.clone()
}

#[test]
fn mcp_stdio_subprocess_runs_full_session_and_all_six_tools_without_modifying_disk() {
    let tmp = create_mcp_sample_workspace("e2e");
    let broken_path = tmp.path.join("broken.faro");
    let ledger_path = tmp.path.join("ledger.faro");
    let service_path = tmp.path.join("service.faro");
    let broken_before = fs::read(&broken_path).unwrap();
    let ledger_before = fs::read(&ledger_path).unwrap();
    let service_before = fs::read(&service_path).unwrap();

    let requests = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"cli-e2e","version":"1.0"}}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"query_audit","arguments":{"module":"ledger.faro","show_private":true}}}"#,
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"std_lookup","arguments":{"symbol":"Vec"}}}"#,
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"speculative_check","arguments":{"edits":[{"file":"broken.faro","content":"pub fn broken_tick() -> u64 uses [Clock] {\n    return Clock.now()\n}\n"}]}}}"#,
        r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"blast_radius","arguments":{"symbol":"Account.debit"}}}"#,
        r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"explain","arguments":{"code":"E_CAP_MISSING"}}}"#,
        r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"run_contracts","arguments":{"symbol":"Account.debit","paths":["ledger.faro"]}}}"#,
    ];

    let root_str = tmp.path.to_str().unwrap();
    let (code, responses, stderr) = run_mcp_subprocess(&["--root", root_str], None, &requests);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert!(stderr.is_empty(), "expected empty stderr, got: {stderr}");
    assert_eq!(
        responses.len(),
        8,
        "expected 8 JSON-RPC responses (notification suppressed)"
    );

    // 1. initialize
    assert_eq!(responses[0].get("id").and_then(Json::as_i64), Some(1));
    let init_res = responses[0].get("result").unwrap();
    assert_eq!(
        init_res.get("protocolVersion").and_then(Json::as_str),
        Some("2025-03-26")
    );
    assert_eq!(
        init_res
            .get("serverInfo")
            .and_then(|s| s.get("name"))
            .and_then(Json::as_str),
        Some("faro-mcp")
    );

    // 2. tools/list
    assert_eq!(responses[1].get("id").and_then(Json::as_i64), Some(2));
    let tools = responses[1]
        .get("result")
        .and_then(|r| r.get("tools"))
        .and_then(Json::as_array)
        .unwrap();
    assert_eq!(tools.len(), 6);

    // 3. query_audit
    let audit_sc = assert_mcp_tool_ok(&responses[2], 3);
    assert_eq!(audit_sc.get("ok").and_then(Json::as_bool), Some(true));
    assert!(audit_sc.get("audit").is_some());

    // 4. std_lookup
    let std_sc = assert_mcp_tool_ok(&responses[3], 4);
    assert!(std_sc.get("count").and_then(Json::as_i64).unwrap_or(0) >= 1);

    // 5. speculative_check fixes broken.faro in-memory and leaves disk byte-for-byte unchanged
    let spec_sc = assert_mcp_tool_ok(&responses[4], 5);
    assert_eq!(
        spec_sc.get("ok").and_then(Json::as_bool),
        Some(true),
        "speculative_check output: {spec_sc:?}"
    );
    assert_eq!(
        spec_sc
            .get("diagnostics")
            .and_then(Json::as_array)
            .map(|d| d.len()),
        Some(0),
        "speculative_check output: {spec_sc:?}"
    );
    assert_eq!(fs::read(&broken_path).unwrap(), broken_before);
    assert_eq!(fs::read(&ledger_path).unwrap(), ledger_before);
    assert_eq!(fs::read(&service_path).unwrap(), service_before);

    // 6. blast_radius
    let blast_sc = assert_mcp_tool_ok(&responses[5], 6);
    let callers = blast_sc
        .get("transitive_callers")
        .and_then(Json::as_array)
        .unwrap();
    assert!(callers.contains(&Json::Str("apply_fee".into())));
    assert!(callers.contains(&Json::Str("settle".into())));

    // 7. explain
    let explain_sc = assert_mcp_tool_ok(&responses[6], 7);
    assert_eq!(explain_sc.get("found").and_then(Json::as_bool), Some(true));

    // 8. run_contracts
    let contracts_sc = assert_mcp_tool_ok(&responses[7], 8);
    assert_eq!(
        contracts_sc.get("found").and_then(Json::as_bool),
        Some(true),
        "run_contracts output: {contracts_sc:?}"
    );
    assert_eq!(
        contracts_sc.get("status").and_then(Json::as_str),
        Some("tier2_passed"),
        "run_contracts output: {contracts_sc:?}"
    );
    let ver = contracts_sc.get("verification").unwrap();
    assert_eq!(ver.get("tier2_passed").and_then(Json::as_bool), Some(true));
    let kill_rate = ver
        .get("kill_rate_pct")
        .and_then(Json::as_i64)
        .expect("kill_rate_pct");
    let props = contracts_sc
        .get("property")
        .and_then(Json::as_array)
        .unwrap();
    assert_eq!(props.len(), 1);
    assert_eq!(props[0].get("passed").and_then(Json::as_bool), Some(true));
    assert_eq!(props[0].get("cases_run").and_then(Json::as_i64), Some(48));
    let muts = contracts_sc
        .get("mutation")
        .and_then(Json::as_array)
        .unwrap();
    assert_eq!(muts.len(), 1);
    assert_eq!(
        muts[0].get("kill_rate_pct").and_then(Json::as_i64),
        Some(kill_rate)
    );
}

#[test]
fn mcp_defaults_root_to_current_dir_and_supports_root_equals_syntax() {
    let tmp = create_mcp_sample_workspace("cwd_and_eq");
    let requests = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"query_audit","arguments":{"module":"ledger.faro"}}}"#,
    ];

    let (code_cwd, resp_cwd, err_cwd) = run_mcp_subprocess(&[], Some(&tmp.path), &requests);
    assert_eq!(code_cwd, Some(0), "stderr: {err_cwd}");
    assert!(err_cwd.is_empty());
    assert_eq!(resp_cwd.len(), 2);
    let audit_cwd = assert_mcp_tool_ok(&resp_cwd[1], 2);
    assert_eq!(audit_cwd.get("ok").and_then(Json::as_bool), Some(true));

    let eq_flag = format!("--root={}", tmp.path.display());
    let (code_eq, resp_eq, err_eq) = run_mcp_subprocess(&[eq_flag.as_str()], None, &requests);
    assert_eq!(code_eq, Some(0), "stderr: {err_eq}");
    assert!(err_eq.is_empty());
    assert_eq!(resp_eq.len(), 2);
    let audit_eq = assert_mcp_tool_ok(&resp_eq[1], 2);
    assert_eq!(audit_eq.get("ok").and_then(Json::as_bool), Some(true));
}

#[test]
fn mcp_returns_exit_2_and_usage_on_invalid_flags_or_bad_root() {
    let tmp = McpTempDir::new("bad_args");
    let file_path = tmp.write("not_a_dir.faro", "pub fn ok() -> u64 { return 1 }\n");
    let missing_dir = tmp.path.join("does_not_exist");

    let cases: &[&[&str]] = &[
        &["mcp", "--bogus"],
        &["mcp", "--root"],
        &["mcp", "--root", ""],
        &["mcp", "--root="],
        &["mcp", "--root", "a", "--root", "b"],
        &["mcp", "--root=a", "--root=b"],
        &["mcp", "extra_positional"],
        &["mcp", "--root", missing_dir.to_str().unwrap()],
        &["mcp", "--root", file_path.to_str().unwrap()],
    ];

    for args in cases {
        let out = faro_bin().args(*args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "args: {args:?}");
        assert!(out.stdout.is_empty(), "args: {args:?}");
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert!(
            stderr.contains("Usage:"),
            "expected Usage on stderr for {args:?}, got: {stderr}"
        );
        assert!(
            stderr.contains("faro mcp"),
            "expected `faro mcp` in usage for {args:?}, got: {stderr}"
        );
    }
}

#[test]
fn run_executes_main_returning_value_or_unit() {
    let tmp = McpTempDir::new("run_ok");
    let ret_val = tmp.write(
        "ret_val.faro",
        "pub fn main() -> u64 {\n    return 40 + 2\n}\n",
    );
    let out_val = faro_bin()
        .args(["run", ret_val.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(
        out_val.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out_val.stderr)
    );
    assert!(out_val.stderr.is_empty());
    assert_eq!(String::from_utf8(out_val.stdout).unwrap(), "42\n");

    let ret_unit = tmp.write(
        "ret_unit.faro",
        "pub fn main() {\n    let x: u64 = 7\n    let _ = x\n}\n",
    );
    let out_unit = faro_bin()
        .args(["run", ret_unit.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(
        out_unit.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out_unit.stderr)
    );
    assert!(out_unit.stderr.is_empty());
    assert!(
        out_unit.stdout.is_empty(),
        "expected empty stdout for Unit return, got: {}",
        String::from_utf8_lossy(&out_unit.stdout)
    );
}

#[test]
fn run_respects_contract_modes_all_pub_and_none() {
    let tmp = McpTempDir::new("run_contracts");
    let pub_contract = tmp.write(
        "pub_contract.faro",
        r#"pub fn guarded(x: u64) -> u64
contract {
    require x > 0
}
{
    return x + 1
}

pub fn main() -> u64 {
    return guarded(0)
}
"#,
    );

    let default_out = faro_bin()
        .args(["run", pub_contract.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(default_out.status.code(), Some(1));
    assert!(default_out.stdout.is_empty());
    let default_err = String::from_utf8(default_out.stderr).unwrap();
    assert!(
        default_err.contains("error: trap[ContractViolation]"),
        "{default_err}"
    );
    assert!(
        default_err.contains("pub_contract.faro:"),
        "expected source span in trap stderr: {default_err}"
    );

    let all_out = faro_bin()
        .args(["run", "--contracts=all", pub_contract.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(all_out.status.code(), Some(1));

    let none_eq_out = faro_bin()
        .args(["run", "--contracts=none", pub_contract.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(
        none_eq_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&none_eq_out.stderr)
    );
    assert_eq!(String::from_utf8(none_eq_out.stdout).unwrap(), "1\n");

    let none_sp_out = faro_bin()
        .args(["run", "--contracts", "none", pub_contract.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(none_sp_out.status.code(), Some(0));
    assert_eq!(String::from_utf8(none_sp_out.stdout).unwrap(), "1\n");

    let priv_contract = tmp.write(
        "priv_contract.faro",
        r#"fn inner_guarded(x: u64) -> u64
contract {
    require x > 0
}
{
    return x + 10
}

pub fn main() -> u64 {
    return inner_guarded(0)
}
"#,
    );
    let priv_all = faro_bin()
        .args(["run", priv_contract.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(priv_all.status.code(), Some(1));

    let priv_pub = faro_bin()
        .args(["run", "--contracts=pub", priv_contract.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(
        priv_pub.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&priv_pub.stderr)
    );
    assert_eq!(String::from_utf8(priv_pub.stdout).unwrap(), "10\n");
}

#[test]
fn run_reports_exit_1_on_missing_main_fail_outcome_and_check_errors() {
    let tmp = McpTempDir::new("run_errors");

    let no_main = tmp.write("no_main.faro", "pub fn helper() -> u64 { return 1 }\n");
    let no_main_out = faro_bin()
        .args(["run", no_main.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(no_main_out.status.code(), Some(1));
    assert!(no_main_out.stdout.is_empty());
    let no_main_err = String::from_utf8(no_main_out.stderr).unwrap();
    assert!(
        no_main_err.contains("error: trap[Custom]:"),
        "{no_main_err}"
    );
    assert!(no_main_err.contains("main"), "{no_main_err}");

    let fail_main = tmp.write(
        "fail_main.faro",
        "pub enum AppErr { Boom }\npub fn main() -> u64 ! AppErr {\n    fail AppErr.Boom\n}\n",
    );
    let fail_out = faro_bin()
        .args(["run", fail_main.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(fail_out.status.code(), Some(1));
    assert!(fail_out.stdout.is_empty());
    let fail_err = String::from_utf8(fail_out.stderr).unwrap();
    assert!(
        fail_err.contains("error: main failed with: AppErr.Boom"),
        "{fail_err}"
    );

    let check_err = tmp.write(
        "check_err.faro",
        "pub fn main() -> u64 {\n    return Clock.now()\n}\n",
    );
    let check_out = faro_bin()
        .args(["run", check_err.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(check_out.status.code(), Some(1));
    assert!(check_out.stdout.is_empty());
    let check_stderr = String::from_utf8(check_out.stderr).unwrap();
    assert!(check_stderr.contains("E_CAP_MISSING"), "{check_stderr}");
}

#[test]
fn run_returns_exit_2_and_usage_on_bad_flags_or_missing_paths() {
    let cases: &[&[&str]] = &[
        &["run"],
        &["run", "--bogus", "unused.faro"],
        &["run", "--contracts"],
        &["run", "--contracts="],
        &["run", "--contracts=invalid", "unused.faro"],
        &["run", "--contracts=all", "--contracts=none", "unused.faro"],
        &[
            "run",
            "--contracts",
            "all",
            "--contracts",
            "pub",
            "unused.faro",
        ],
        &["run", "/nonexistent/does_not_exist.faro"],
    ];

    for args in cases {
        let out = faro_bin().args(*args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "args: {args:?}");
        assert!(out.stdout.is_empty(), "args: {args:?}");
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert!(
            stderr.contains("Usage:"),
            "args: {args:?}, stderr: {stderr}"
        );
        assert!(
            stderr.contains("faro run"),
            "args: {args:?}, stderr: {stderr}"
        );
    }
}

#[test]
fn test_command_runs_service_order_test_in_text_and_json_modes() {
    let tmp = McpTempDir::new("test_order");
    let caps = tmp.write(
        "caps.faro",
        r#"pub cap Db {
    fn find_user(self, id: u64) -> User ! DbErr uses [Alloc, Async]
    fn insert_order(self, user_id: u64, amount_cents: u64) -> OrderId ! DbErr uses [Alloc, Async]
}

pub cap Backend = [Alloc, Async, Db]
"#,
    );
    let fake_db = tmp.write(
        "fake_db.faro",
        r#"pub struct FakeDb {
    pub has_user: bool,
    pub seeded_user: User,
}

impl FakeDb {
    pub fn empty() -> FakeDb {
        return FakeDb(
            has_user: false,
            seeded_user: User(id: 0, name: ""),
        )
    }
}

impl Db for FakeDb {
    fn find_user(self, id: u64) -> User ! DbErr uses [Alloc, Async] {
        let _ = id
        fail DbErr.NotFound
    }

    fn insert_order(self, user_id: u64, amount_cents: u64) -> OrderId ! DbErr uses [Alloc, Async] {
        let _ = user_id
        let _ = amount_cents
        return OrderId(raw: 1)
    }
}
"#,
    );
    let spec_test = repo_root().join("spec/examples/valid/07_service_order_test.faro");

    let text_out = faro_bin()
        .args([
            "test",
            caps.to_str().unwrap(),
            fake_db.to_str().unwrap(),
            spec_test.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        text_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&text_out.stderr)
    );
    assert!(text_out.stderr.is_empty());
    let text_stdout = String::from_utf8(text_out.stdout).unwrap();
    assert!(text_stdout.contains("PASS "), "{text_stdout}");
    assert!(
        text_stdout.contains("missing_user_maps_to_api_err"),
        "{text_stdout}"
    );
    assert!(
        text_stdout.contains("test result: ok. 1 passed; 0 failed"),
        "{text_stdout}"
    );

    let json_out = faro_bin()
        .args([
            "test",
            "--json",
            caps.to_str().unwrap(),
            fake_db.to_str().unwrap(),
            spec_test.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        json_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&json_out.stderr)
    );
    assert!(json_out.stderr.is_empty());
    let json_stdout = String::from_utf8(json_out.stdout).unwrap();
    let parsed = parse_json(json_stdout.trim()).expect("valid test JSON output");
    assert_eq!(parsed.get("ok").and_then(Json::as_bool), Some(true));
    assert!(parsed.get("elapsed_ms").and_then(Json::as_i64).is_some());
    assert_eq!(parsed.get("passed").and_then(Json::as_i64), Some(1));
    assert_eq!(parsed.get("failed").and_then(Json::as_i64), Some(0));
    let tests = parsed.get("tests").and_then(Json::as_array).unwrap();
    assert_eq!(tests.len(), 1);
    assert_eq!(
        tests[0].get("name").and_then(Json::as_str),
        Some("missing_user_maps_to_api_err")
    );
    assert_eq!(
        tests[0].get("module").and_then(Json::as_str),
        Some(spec_test.to_str().unwrap())
    );
    assert!(tests[0].get("elapsed_ms").and_then(Json::as_i64).is_some());
    assert_eq!(tests[0].get("passed").and_then(Json::as_bool), Some(true));
    assert!(tests[0].get("error").is_none());
}

#[test]
fn test_command_supports_filter_and_reports_failing_test_and_contracts() {
    let tmp = McpTempDir::new("test_filter_fail");
    let multi = tmp.write(
        "multi.faro",
        r#"@test
fn alpha_one() {
    assert(1 + 1 == 2)
}

@test
fn alpha_two() {
    assert(2 + 2 == 4)
}

@test
fn beta_three() {
    assert(3 + 3 == 6)
}
"#,
    );

    let filtered_sp = faro_bin()
        .args([
            "test",
            "--json",
            "--filter",
            "alpha",
            multi.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(filtered_sp.status.code(), Some(0));
    let sp_json = parse_json(String::from_utf8(filtered_sp.stdout).unwrap().trim()).unwrap();
    assert_eq!(sp_json.get("ok").and_then(Json::as_bool), Some(true));
    assert_eq!(sp_json.get("passed").and_then(Json::as_i64), Some(2));
    assert_eq!(sp_json.get("failed").and_then(Json::as_i64), Some(0));
    let sp_tests = sp_json.get("tests").and_then(Json::as_array).unwrap();
    assert_eq!(sp_tests.len(), 2);
    assert_eq!(
        sp_tests[0].get("name").and_then(Json::as_str),
        Some("alpha_one")
    );
    assert_eq!(
        sp_tests[1].get("name").and_then(Json::as_str),
        Some("alpha_two")
    );

    let filtered_eq = faro_bin()
        .args(["test", "--json", "--filter=beta", multi.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(filtered_eq.status.code(), Some(0));
    let eq_json = parse_json(String::from_utf8(filtered_eq.stdout).unwrap().trim()).unwrap();
    assert_eq!(eq_json.get("passed").and_then(Json::as_i64), Some(1));
    assert_eq!(eq_json.get("failed").and_then(Json::as_i64), Some(0));

    let failing = tmp.write(
        "failing.faro",
        r#"@test
fn passes() {
    assert(true)
}

@test
fn fails_assert() {
    assert(false)
}
"#,
    );
    let fail_text = faro_bin()
        .args(["test", failing.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(fail_text.status.code(), Some(1));
    let fail_text_stdout = String::from_utf8(fail_text.stdout).unwrap();
    assert!(fail_text_stdout.contains("PASS "), "{fail_text_stdout}");
    assert!(fail_text_stdout.contains("FAIL "), "{fail_text_stdout}");
    assert!(
        fail_text_stdout.contains("test result: FAILED. 1 passed; 1 failed"),
        "{fail_text_stdout}"
    );

    let fail_json = faro_bin()
        .args(["test", "--json", failing.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(fail_json.status.code(), Some(1));
    assert!(fail_json.stderr.is_empty());
    let fail_parsed = parse_json(String::from_utf8(fail_json.stdout).unwrap().trim()).unwrap();
    assert_eq!(fail_parsed.get("ok").and_then(Json::as_bool), Some(false));
    assert_eq!(fail_parsed.get("passed").and_then(Json::as_i64), Some(1));
    assert_eq!(fail_parsed.get("failed").and_then(Json::as_i64), Some(1));
    let fail_cases = fail_parsed.get("tests").and_then(Json::as_array).unwrap();
    assert_eq!(fail_cases.len(), 2);
    assert_eq!(
        fail_cases[0].get("passed").and_then(Json::as_bool),
        Some(true)
    );
    assert_eq!(
        fail_cases[1].get("passed").and_then(Json::as_bool),
        Some(false)
    );
    assert!(fail_cases[1]
        .get("error")
        .and_then(Json::as_str)
        .is_some_and(|e| !e.is_empty()));

    let contract_test = tmp.write(
        "contract_test.faro",
        r#"pub fn need_pos(x: u64) -> u64
contract {
    require x > 0
}
{
    return x
}

@test
fn calls_with_zero() {
    let _ = need_pos(0)
}
"#,
    );
    let contract_fail = faro_bin()
        .args(["test", contract_test.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(contract_fail.status.code(), Some(1));

    let contract_none = faro_bin()
        .args(["test", "--contracts=none", contract_test.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(contract_none.status.code(), Some(0));
}

#[test]
fn test_command_reports_check_errors_and_bad_flags() {
    let tmp = McpTempDir::new("test_diag_and_flags");
    let broken = tmp.write(
        "broken.faro",
        "pub fn bad() -> u64 { return Clock.now() }\n",
    );

    let text_err = faro_bin()
        .args(["test", broken.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(text_err.status.code(), Some(1));
    assert!(text_err.stdout.is_empty());
    let text_stderr = String::from_utf8(text_err.stderr).unwrap();
    assert!(text_stderr.contains("E_CAP_MISSING"), "{text_stderr}");

    let json_err = faro_bin()
        .args(["test", "--json", broken.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(json_err.status.code(), Some(1));
    assert!(json_err.stderr.is_empty());
    let parsed = parse_json(String::from_utf8(json_err.stdout).unwrap().trim()).unwrap();
    assert_eq!(parsed.get("ok").and_then(Json::as_bool), Some(false));
    assert_eq!(parsed.get("passed").and_then(Json::as_i64), Some(0));
    assert_eq!(parsed.get("failed").and_then(Json::as_i64), Some(0));
    assert_eq!(
        parsed
            .get("tests")
            .and_then(Json::as_array)
            .map(<[Json]>::len),
        Some(0)
    );
    let diags = parsed.get("diagnostics").and_then(Json::as_array).unwrap();
    assert!(!diags.is_empty());
    assert_eq!(
        diags[0].get("code").and_then(Json::as_str),
        Some("E_CAP_MISSING")
    );
    let patches = diags[0]
        .get("verified_patches")
        .and_then(Json::as_array)
        .unwrap();
    assert!(!patches.is_empty());
    assert_eq!(
        patches[0].get("verified").and_then(Json::as_bool),
        Some(true)
    );

    let bad_cases: &[&[&str]] = &[
        &["test"],
        &["test", "--bogus", "unused.faro"],
        &["test", "--filter"],
        &["test", "--filter", ""],
        &["test", "--filter="],
        &["test", "--filter", "a", "--filter", "b", "unused.faro"],
        &["test", "--filter=a", "--filter=b", "unused.faro"],
        &["test", "--contracts"],
        &["test", "--contracts", ""],
        &["test", "--contracts="],
        &["test", "--contracts=invalid", "unused.faro"],
        &["test", "--contracts=all", "--contracts=none", "unused.faro"],
        &[
            "test",
            "--contracts",
            "all",
            "--contracts",
            "pub",
            "unused.faro",
        ],
        &["test", "/nonexistent/does_not_exist.faro"],
    ];
    for args in bad_cases {
        let out = faro_bin().args(*args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "args: {args:?}");
        assert!(out.stdout.is_empty(), "args: {args:?}");
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert!(
            stderr.contains("Usage:"),
            "args: {args:?}, stderr: {stderr}"
        );
        assert!(
            stderr.contains("faro test"),
            "args: {args:?}, stderr: {stderr}"
        );
    }
}

#[test]
fn test_verify_json_passes_on_ledger_contract_and_verify_find() {
    let ledger = repo_root().join("spec/examples/valid/01_ledger_contract.faro");
    let ledger_out = faro_bin()
        .args(["test", "--verify", "--json", ledger.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(
        ledger_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&ledger_out.stderr)
    );
    assert!(ledger_out.stderr.is_empty());
    let ledger_json =
        parse_json(String::from_utf8(ledger_out.stdout).unwrap().trim()).expect("valid JSON");
    assert_eq!(ledger_json.get("ok").and_then(Json::as_bool), Some(true));
    let ledger_ver = ledger_json
        .get("verification")
        .and_then(Json::as_array)
        .expect("verification array");
    assert_eq!(ledger_ver.len(), 1);
    assert_eq!(
        ledger_ver[0].get("fn_name").and_then(Json::as_str),
        Some("debit")
    );
    assert_eq!(
        ledger_ver[0].get("status").and_then(Json::as_str),
        Some("passed")
    );
    assert_eq!(
        ledger_ver[0].get("kill_rate_pct").and_then(Json::as_i64),
        Some(50)
    );

    let find = repo_root().join("spec/examples/valid/09_verify_find.faro");
    let find_out = faro_bin()
        .args(["test", "--verify", "--json", find.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(
        find_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&find_out.stderr)
    );
    assert!(find_out.stderr.is_empty());
    let find_json =
        parse_json(String::from_utf8(find_out.stdout).unwrap().trim()).expect("valid JSON");
    assert_eq!(find_json.get("ok").and_then(Json::as_bool), Some(true));
    let find_ver = find_json
        .get("verification")
        .and_then(Json::as_array)
        .expect("verification array");
    assert_eq!(find_ver.len(), 1);
    assert_eq!(
        find_ver[0].get("fn_name").and_then(Json::as_str),
        Some("find")
    );
    assert_eq!(
        find_ver[0].get("status").and_then(Json::as_str),
        Some("passed")
    );
    let find_kill = find_ver[0]
        .get("kill_rate_pct")
        .and_then(Json::as_i64)
        .expect("kill_rate_pct");
    assert!(
        find_kill >= 80,
        "expected >= 80% kill rate on find, got {find_kill}"
    );
}

#[test]
fn test_verify_reports_counterexample_and_exits_1_on_contract_violation() {
    let tmp = McpTempDir::new("test_verify_fail");
    let buggy = tmp.write(
        "buggy.faro",
        r#"pub fn add_buggy(a: u64, b: u64) -> u64
contract {
    ensure result == a + b
}
{
    return a
}

@test
fn smoke_unit_passes() {
    assert(add_buggy(5, 0) == 5)
}
"#,
    );

    let json_out = faro_bin()
        .args(["test", "--verify", "--json", buggy.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(json_out.status.code(), Some(1));
    assert!(json_out.stderr.is_empty());
    let parsed =
        parse_json(String::from_utf8(json_out.stdout).unwrap().trim()).expect("valid JSON");
    assert_eq!(parsed.get("ok").and_then(Json::as_bool), Some(false));
    assert_eq!(parsed.get("passed").and_then(Json::as_i64), Some(1));
    assert_eq!(parsed.get("failed").and_then(Json::as_i64), Some(0));
    let ver = parsed
        .get("verification")
        .and_then(Json::as_array)
        .expect("verification array");
    assert_eq!(ver.len(), 1);
    assert_eq!(
        ver[0].get("fn_name").and_then(Json::as_str),
        Some("add_buggy")
    );
    assert_eq!(ver[0].get("status").and_then(Json::as_str), Some("failed"));
    let ce = ver[0]
        .get("counterexample")
        .expect("concrete counterexample expected");
    assert!(ce
        .get("args")
        .and_then(Json::as_array)
        .is_some_and(|a| a.len() == 2));
    assert!(ce
        .get("message")
        .and_then(Json::as_str)
        .is_some_and(|m| !m.is_empty()));

    let text_out = faro_bin()
        .args(["test", "--verify", buggy.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(text_out.status.code(), Some(1));
    let text_stdout = String::from_utf8(text_out.stdout).unwrap();
    assert!(text_stdout.contains("PASS "), "{text_stdout}");
    assert!(text_stdout.contains("VERIFY FAIL "), "{text_stdout}");
    assert!(text_stdout.contains("add_buggy"), "{text_stdout}");
}

#[test]
fn audit_verify_populates_tier2_status_and_kill_rate_in_text_and_json() {
    let ledger = repo_root().join("spec/examples/valid/01_ledger_contract.faro");
    let ledger_out = faro_bin()
        .args(["audit", "--verify", ledger.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(
        ledger_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&ledger_out.stderr)
    );
    assert!(ledger_out.stderr.is_empty());
    let ledger_text = String::from_utf8(ledger_out.stdout).unwrap();
    assert!(ledger_text.contains("Tier 2 passed"), "{ledger_text}");
    assert!(ledger_text.contains("kill rate 50%"), "{ledger_text}");

    let find = repo_root().join("spec/examples/valid/09_verify_find.faro");
    let find_out = faro_bin()
        .args(["audit", "--verify", "--json", find.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(
        find_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&find_out.stderr)
    );
    assert!(find_out.stderr.is_empty());
    let find_json =
        parse_json(String::from_utf8(find_out.stdout).unwrap().trim()).expect("valid JSON");
    assert_eq!(find_json.get("ok").and_then(Json::as_bool), Some(true));
    let modules = find_json
        .get("modules")
        .and_then(Json::as_array)
        .expect("modules array");
    let pub_fns = modules[0]
        .get("pub_fns")
        .and_then(Json::as_array)
        .expect("pub_fns array");
    let ver = pub_fns[0].get("verification").expect("verification object");
    assert_eq!(ver.get("tier2_passed").and_then(Json::as_bool), Some(true));
    let kill_rate = ver
        .get("kill_rate_pct")
        .and_then(Json::as_i64)
        .expect("kill_rate_pct");
    assert!(
        kill_rate >= 80,
        "expected >= 80% kill rate on find, got {kill_rate}"
    );
}

#[test]
fn audit_verify_handles_inline_mod_functions() {
    let tmp = McpTempDir::new("audit_verify_mod");
    let mod_file = tmp.write(
        "inline_mod.faro",
        r#"mod math {
    pub fn add_one(x: u64) -> u64
    contract {
        require x < 100
        ensure result == x + 1
    }
    {
        return x + 1
    }
}
"#,
    );

    let out = faro_bin()
        .args(["audit", "--verify", "--json", mod_file.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed = parse_json(String::from_utf8(out.stdout).unwrap().trim()).expect("valid JSON");
    let modules = parsed.get("modules").and_then(Json::as_array).unwrap();
    let pub_fns = modules[0].get("pub_fns").and_then(Json::as_array).unwrap();
    assert_eq!(
        pub_fns[0].get("name").and_then(Json::as_str),
        Some("add_one")
    );
    let ver = pub_fns[0].get("verification").unwrap();
    assert_eq!(ver.get("tier2_passed").and_then(Json::as_bool), Some(true));
    assert!(ver.get("kill_rate_pct").and_then(Json::as_i64).is_some());
}

#[test]
fn test_verify_filter_matches_substrings_consistently_with_run_tests() {
    let ledger = repo_root().join("spec/examples/valid/01_ledger_contract.faro");
    let out = faro_bin()
        .args([
            "test",
            "--verify",
            "--filter",
            "deb",
            "--json",
            ledger.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.stderr.is_empty());
    let parsed = parse_json(String::from_utf8(out.stdout).unwrap().trim()).expect("valid JSON");
    assert_eq!(parsed.get("ok").and_then(Json::as_bool), Some(true));
    let ver = parsed
        .get("verification")
        .and_then(Json::as_array)
        .expect("verification array");
    assert_eq!(ver.len(), 1);
    assert_eq!(ver[0].get("fn_name").and_then(Json::as_str), Some("debit"));
    assert_eq!(ver[0].get("status").and_then(Json::as_str), Some("passed"));
    assert_eq!(ver[0].get("kill_rate_pct").and_then(Json::as_i64), Some(50));

    let empty_out = faro_bin()
        .args([
            "test",
            "--verify",
            "--filter",
            "no_such_substr",
            "--json",
            ledger.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(empty_out.status.code(), Some(0));
    let empty_parsed =
        parse_json(String::from_utf8(empty_out.stdout).unwrap().trim()).expect("valid JSON");
    assert_eq!(empty_parsed.get("ok").and_then(Json::as_bool), Some(true));
    let empty_ver = empty_parsed
        .get("verification")
        .and_then(Json::as_array)
        .expect("verification array");
    assert!(empty_ver.is_empty());
}

#[test]
fn build_emit_bin_compiles_and_runs_native_binary() {
    let tmp = McpTempDir::new("build_bin");
    let ok_src = tmp.write(
        "ok_app.faro",
        r#"pub fn add_checked(a: u64, b: u64) -> u64
contract {
    require a < 1000
    ensure result == a + b
}
{
    return a + b
}

pub fn main() {
    let total = add_checked(20, 22)
    assert(total == 42)
}
"#,
    );
    let ok_exe = tmp.path.join("out/ok_app");
    let build_ok = faro_bin()
        .args([
            "build",
            "--emit=bin",
            "--contracts=all",
            "--opt=2",
            "--out",
            ok_exe.to_str().unwrap(),
            ok_src.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        build_ok.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&build_ok.stderr)
    );
    assert!(
        ok_exe.is_file(),
        "expected output binary {}",
        ok_exe.display()
    );

    let run_ok = Command::new(&ok_exe).output().unwrap();
    assert_eq!(
        run_ok.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&run_ok.stderr)
    );

    let trap_src = tmp.write(
        "trap_app.faro",
        r#"pub fn require_pos(x: u64) -> u64
contract {
    require x > 0
}
{
    return x
}

pub fn main() {
    let _ = require_pos(0)
}
"#,
    );

    let pub_exe = tmp.path.join("out/trap_pub");
    let build_pub = faro_bin()
        .args([
            "build",
            "--emit=bin",
            "--contracts=pub",
            "--out",
            pub_exe.to_str().unwrap(),
            trap_src.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        build_pub.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&build_pub.stderr)
    );
    let run_pub = Command::new(&pub_exe).output().unwrap();
    assert_eq!(
        run_pub.status.code(),
        Some(101),
        "expected contract trap 101 under --contracts=pub, stderr: {}",
        String::from_utf8_lossy(&run_pub.stderr)
    );

    let none_exe = tmp.path.join("out/trap_none");
    let build_none = faro_bin()
        .args([
            "build",
            "--emit=bin",
            "--contracts=none",
            "--out",
            none_exe.to_str().unwrap(),
            trap_src.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        build_none.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&build_none.stderr)
    );
    let run_none = Command::new(&none_exe).output().unwrap();
    assert_eq!(
        run_none.status.code(),
        Some(0),
        "expected exit 0 under --contracts=none, stderr: {}",
        String::from_utf8_lossy(&run_none.stderr)
    );
}

#[test]
fn build_emit_lib_and_header_links_external_c11_host() {
    let tmp = McpTempDir::new("build_lib");
    let ledger_src = tmp.write(
        "ledger.faro",
        r#"@repr(C)
pub struct Account {
    pub id: u64,
    pub balance: u64,
    pub frozen: bool,
    pub updated_at: u64,
}

pub enum LedgerErr {
    Insufficient,
    Frozen,
}

pub fn can_debit(acc: Account, amount: u64) -> bool {
    return !acc.frozen && amount > 0 && acc.balance >= amount
}

pub fn debit(inout acc: Account, amount: u64, now: u64) -> u64 ! LedgerErr
contract {
    require amount > 0
    ensure  result == old(acc.balance) - amount
    ensure  acc.balance == result
    onfail  acc.balance == old(acc.balance)
    onfail  acc.updated_at == old(acc.updated_at)
} {
    if acc.frozen {
        fail LedgerErr.Frozen
    }
    if acc.balance < amount {
        fail LedgerErr.Insufficient
    }
    acc.balance = acc.balance - amount
    acc.updated_at = now
    return acc.balance
}
"#,
    );

    let host_include_dir = tmp.path.join("host_include");
    let host_dir = tmp.path.join("host");
    fs::create_dir_all(&host_include_dir).unwrap();
    fs::create_dir_all(&host_dir).unwrap();

    let lib_a = host_dir.join("libfaro_ledger.a");
    let header_h = host_include_dir.join("faro_ledger.h");

    let build_out = faro_bin()
        .args([
            "build",
            "--emit=lib",
            "--contracts=pub",
            "--prefix",
            "faro_ledger",
            "--out",
            lib_a.to_str().unwrap(),
            "--header",
            header_h.to_str().unwrap(),
            ledger_src.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        build_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&build_out.stderr)
    );
    assert!(lib_a.is_file(), "missing {}", lib_a.display());
    assert!(header_h.is_file(), "missing {}", header_h.display());

    let host_c = host_dir.join("host.c");
    fs::write(
        &host_c,
        r#"#include "faro_ledger.h"
#include <assert.h>
#include <string.h>

int main(int argc, char **argv) {
    faro_ledger_init();

    Account acc = {
        .id = 1u,
        .balance = 100u,
        .frozen = false,
        .updated_at = 10u
    };

    if (argc > 1 && strcmp(argv[1], "--trap-zero") == 0) {
        (void)faro_ledger_debit(&acc, 0u, 20u);
        return 0;
    }

    assert(faro_ledger_can_debit(acc, 25u) == true);
    assert(faro_ledger_can_debit(acc, 500u) == false);

    faro_ledger_debit_result res = faro_ledger_debit(&acc, 25u, 50u);
    assert(res.is_ok == true);
    assert(res.ok == 75u);
    assert(acc.balance == 75u);
    assert(acc.updated_at == 50u);

    faro_ledger_debit_result fail_res = faro_ledger_debit(&acc, 200u, 60u);
    assert(fail_res.is_ok == false);
    assert(fail_res.err == LedgerErr_Insufficient);

    faro_ledger_cleanup();
    assert(faro_ledger_live_allocs() == 0);
    return 0;
}
"#,
    )
    .unwrap();

    let host_exe = host_dir.join("host");
    let cc_bin = std::env::var("CC").unwrap_or_else(|_| "cc".to_string());
    let cc_out = Command::new(&cc_bin)
        .args([
            "-std=c11",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-I",
            host_include_dir.to_str().unwrap(),
            host_c.to_str().unwrap(),
            lib_a.to_str().unwrap(),
            "-o",
            host_exe.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        cc_out.status.success(),
        "C11 host compile failed: {}",
        String::from_utf8_lossy(&cc_out.stderr)
    );

    let run_ok = Command::new(&host_exe).output().unwrap();
    assert_eq!(
        run_ok.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&run_ok.stderr)
    );

    let run_trap = Command::new(&host_exe).arg("--trap-zero").output().unwrap();
    assert_eq!(
        run_trap.status.code(),
        Some(101),
        "expected exit 101 for amount == 0 trap, stderr: {}",
        String::from_utf8_lossy(&run_trap.stderr)
    );
}

#[test]
fn build_emit_c_writes_standalone_c11_and_runtime() {
    let tmp = McpTempDir::new("build_c");
    let prog_src = tmp.write(
        "prog.faro",
        r#"pub fn square(n: u64) -> u64 {
    return n * n
}

pub fn main() {
    assert(square(7) == 49)
}
"#,
    );
    let c_dir = tmp.path.join("c_out");
    let out_c = c_dir.join("prog.c");

    let build_out = faro_bin()
        .args([
            "build",
            "--emit=c",
            "--out",
            out_c.to_str().unwrap(),
            prog_src.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        build_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&build_out.stderr)
    );
    let rt_h = c_dir.join("faro_rt.h");
    let rt_c = c_dir.join("faro_rt.c");
    assert!(out_c.is_file(), "missing {}", out_c.display());
    assert!(rt_h.is_file(), "missing {}", rt_h.display());
    assert!(rt_c.is_file(), "missing {}", rt_c.display());

    let exe = c_dir.join("prog_exe");
    let cc_bin = std::env::var("CC").unwrap_or_else(|_| "cc".to_string());
    let cc_out = Command::new(&cc_bin)
        .args([
            "-std=c11",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-I",
            c_dir.to_str().unwrap(),
            out_c.to_str().unwrap(),
            rt_c.to_str().unwrap(),
            "-o",
            exe.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        cc_out.status.success(),
        "standalone C11 compile failed: {}",
        String::from_utf8_lossy(&cc_out.stderr)
    );

    let run_out = Command::new(&exe).output().unwrap();
    assert_eq!(
        run_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&run_out.stderr)
    );
}

#[test]
fn build_emit_wasm_and_arg_validation() {
    let tmp = McpTempDir::new("build_wasm_args");
    let lib_src = tmp.write(
        "lib_only.faro",
        r#"pub fn add_one(x: u64) -> u64 {
    return x + 1
}
"#,
    );

    let bad_emit = faro_bin()
        .args(["build", "--emit=bogus", lib_src.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(bad_emit.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad_emit.stderr).contains("Usage:"));

    let dup_opt = faro_bin()
        .args(["build", "--opt=0", "--opt=2", lib_src.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(dup_opt.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&dup_opt.stderr).contains("Usage:"));

    let bad_opt = faro_bin()
        .args(["build", "--opt=3", lib_src.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(bad_opt.status.code(), Some(2));

    let missing_input = faro_bin().args(["build"]).output().unwrap();
    assert_eq!(missing_input.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&missing_input.stderr).contains("Usage:"));

    let bin_no_main = faro_bin()
        .args(["build", "--emit=bin", lib_src.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(bin_no_main.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&bin_no_main.stderr).contains("main"));

    let wasm_out_path = tmp.path.join("wasm_out/lib_only.wasm");
    let wasm_out = faro_bin()
        .args([
            "build",
            "--emit=wasm",
            "--out",
            wasm_out_path.to_str().unwrap(),
            lib_src.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        wasm_out.status.code(),
        Some(0),
        "faro build --emit=wasm failed: stderr={}",
        String::from_utf8_lossy(&wasm_out.stderr)
    );
    assert!(
        wasm_out_path.is_file(),
        "expected wasm output {}",
        wasm_out_path.display()
    );
    let wasm_bytes = fs::read(&wasm_out_path).unwrap();
    assert!(
        wasm_bytes.starts_with(b"\0asm\x01\x00\x00\x00"),
        "expected WebAssembly 1.0 magic header"
    );

    let node_out = Command::new("node")
        .arg("-e")
        .arg(
            "const fs=require('fs'),assert=require('assert');\
             (async()=>{const {instance}=await WebAssembly.instantiate(fs.readFileSync(process.argv[1]));\
             assert.strictEqual(instance.exports.add_one(41n),42n);})()\
             .catch(e=>{console.error(e);process.exit(1);});",
        )
        .arg(&wasm_out_path)
        .output()
        .expect("run node to verify emitted wasm");
    assert!(
        node_out.status.success(),
        "node failed to execute emitted wasm: stdout={}, stderr={}",
        String::from_utf8_lossy(&node_out.stdout),
        String::from_utf8_lossy(&node_out.stderr)
    );
}

#[test]
fn test_backend_c11_runs_phase0b_algorithm_and_service_suites() {
    let root = repo_root();
    let a05_ref = root.join("bench/phase0b/references/faro/a05_bounded_ring_buf.faro");
    let a05_test = root.join("bench/phase0b/tests/a05_bounded_ring_buf_test.faro");

    let a05_out = faro_bin()
        .args([
            "test",
            "--backend=c11",
            "--json",
            a05_ref.to_str().unwrap(),
            a05_test.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        a05_out.status.code(),
        Some(0),
        "a05 stderr: {}\nstdout: {}",
        String::from_utf8_lossy(&a05_out.stderr),
        String::from_utf8_lossy(&a05_out.stdout)
    );
    let a05_json =
        parse_json(String::from_utf8(a05_out.stdout).unwrap().trim()).expect("valid JSON");
    assert_eq!(a05_json.get("ok").and_then(Json::as_bool), Some(true));
    assert!(a05_json.get("passed").and_then(Json::as_i64).unwrap_or(0) >= 2);
    assert_eq!(a05_json.get("failed").and_then(Json::as_i64), Some(0));

    let s02_ref = root.join("bench/phase0b/references/faro/s02_ledger_transfer_atomic.faro");
    let s02_test = root.join("bench/phase0b/tests/s02_ledger_transfer_atomic_test.faro");

    let s02_out = faro_bin()
        .args([
            "test",
            "--backend=c11",
            "--json",
            s02_ref.to_str().unwrap(),
            s02_test.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        s02_out.status.code(),
        Some(0),
        "s02 stderr: {}\nstdout: {}",
        String::from_utf8_lossy(&s02_out.stderr),
        String::from_utf8_lossy(&s02_out.stdout)
    );
    let s02_json =
        parse_json(String::from_utf8(s02_out.stdout).unwrap().trim()).expect("valid JSON");
    assert_eq!(s02_json.get("ok").and_then(Json::as_bool), Some(true));
    assert!(s02_json.get("passed").and_then(Json::as_i64).unwrap_or(0) >= 2);
    assert_eq!(s02_json.get("failed").and_then(Json::as_i64), Some(0));

    // Verify --filter narrows executed tests to matching test names only.
    let filtered_out = faro_bin()
        .args([
            "test",
            "--backend=c11",
            "--filter",
            "wraparound",
            "--json",
            a05_ref.to_str().unwrap(),
            a05_test.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        filtered_out.status.code(),
        Some(0),
        "filtered stderr: {}",
        String::from_utf8_lossy(&filtered_out.stderr)
    );
    let filtered_json =
        parse_json(String::from_utf8(filtered_out.stdout).unwrap().trim()).expect("valid JSON");
    assert_eq!(filtered_json.get("ok").and_then(Json::as_bool), Some(true));
    assert_eq!(filtered_json.get("passed").and_then(Json::as_i64), Some(1));
    assert_eq!(filtered_json.get("failed").and_then(Json::as_i64), Some(0));
    let filtered_tests = filtered_json
        .get("tests")
        .and_then(Json::as_array)
        .expect("tests array");
    assert_eq!(filtered_tests.len(), 1);
    assert_eq!(
        filtered_tests[0].get("name").and_then(Json::as_str),
        Some("test_ring_buf_fifo_wraparound_and_len")
    );
}

#[test]
fn test_backend_c11_reports_failure_and_rejects_invalid_flags() {
    let tmp = McpTempDir::new("test_c11_fail");
    let trap_src = tmp.write(
        "trap_tests.faro",
        r#"fn require_pos(x: u64) -> u64
contract {
    require x > 0
}
{
    return x
}

@test
fn test_first_passes() {
    assert(require_pos(5) == 5)
}

@test
fn test_second_traps() {
    let _ = require_pos(0)
}
"#,
    );

    let fail_out = faro_bin()
        .args([
            "test",
            "--backend=c11",
            "--json",
            trap_src.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        fail_out.status.code(),
        Some(1),
        "expected exit 1, stdout: {}, stderr: {}",
        String::from_utf8_lossy(&fail_out.stdout),
        String::from_utf8_lossy(&fail_out.stderr)
    );
    let fail_json =
        parse_json(String::from_utf8(fail_out.stdout).unwrap().trim()).expect("valid JSON");
    assert_eq!(fail_json.get("ok").and_then(Json::as_bool), Some(false));
    assert_eq!(fail_json.get("passed").and_then(Json::as_i64), Some(1));
    assert_eq!(fail_json.get("failed").and_then(Json::as_i64), Some(1));
    let cases = fail_json
        .get("tests")
        .and_then(Json::as_array)
        .expect("tests array");
    assert_eq!(cases.len(), 2);
    assert_eq!(cases[0].get("passed").and_then(Json::as_bool), Some(true));
    assert_eq!(cases[1].get("passed").and_then(Json::as_bool), Some(false));
    assert!(cases[1]
        .get("error")
        .and_then(Json::as_str)
        .is_some_and(|e| !e.is_empty()));

    // Fallible @test failing returns exit 1 with FARO_TEST_FAIL recorded.
    let fallible_src = tmp.write(
        "fallible_test.faro",
        r#"enum MyErr {
    Boom,
}

@test
fn test_fallible_boom() -> u64 ! MyErr {
    fail MyErr.Boom
}
"#,
    );
    let fallible_out = faro_bin()
        .args([
            "test",
            "--backend=c11",
            "--json",
            fallible_src.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(fallible_out.status.code(), Some(1));
    let fallible_json =
        parse_json(String::from_utf8(fallible_out.stdout).unwrap().trim()).expect("valid JSON");
    assert_eq!(fallible_json.get("ok").and_then(Json::as_bool), Some(false));
    assert_eq!(fallible_json.get("failed").and_then(Json::as_i64), Some(1));
    let fallible_cases = fallible_json
        .get("tests")
        .and_then(Json::as_array)
        .expect("tests array");
    assert_eq!(
        fallible_cases[0].get("error").and_then(Json::as_str),
        Some("FARO_TEST_FAIL test_fallible_boom")
    );

    // Invalid flag combinations exit 2.
    let verify_c11 = faro_bin()
        .args([
            "test",
            "--backend=c11",
            "--verify",
            trap_src.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(verify_c11.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&verify_c11.stderr)
        .contains("--verify is only supported with --backend=mir."));

    let invalid_backend = faro_bin()
        .args(["test", "--backend=invalid", trap_src.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(invalid_backend.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&invalid_backend.stderr).contains("Usage:"));

    let dup_backend = faro_bin()
        .args([
            "test",
            "--backend=mir",
            "--backend=c11",
            trap_src.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(dup_backend.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&dup_backend.stderr).contains("Usage:"));
}

#[test]
fn build_freestanding_emit_obj_on_05_and_06_examples() {
    let tmp = McpTempDir::new("build_freestanding_obj");
    let root = repo_root();
    let ex_05 = root.join("spec/examples/valid/05_systems_static_ffi.faro");
    let ex_06 = root.join("spec/examples/valid/06_kernel_uart.faro");
    let sys_o = tmp.path.join("sys.o");
    let uart_o = tmp.path.join("uart.o");

    let out_05 = faro_bin()
        .args([
            "build",
            "--freestanding",
            "--emit=obj",
            "--out",
            sys_o.to_str().unwrap(),
            ex_05.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        out_05.status.code(),
        Some(0),
        "05_systems_static_ffi stderr: {}",
        String::from_utf8_lossy(&out_05.stderr)
    );
    assert!(sys_o.is_file(), "missing {}", sys_o.display());
    assert!(
        fs::metadata(&sys_o).unwrap().len() > 0,
        "expected non-empty {}",
        sys_o.display()
    );

    // Default --emit under --freestanding should be obj.
    let out_06 = faro_bin()
        .args([
            "build",
            "--freestanding",
            "--out",
            uart_o.to_str().unwrap(),
            ex_06.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        out_06.status.code(),
        Some(0),
        "06_kernel_uart stderr: {}",
        String::from_utf8_lossy(&out_06.stderr)
    );
    assert!(uart_o.is_file(), "missing {}", uart_o.display());
    assert!(
        fs::metadata(&uart_o).unwrap().len() > 0,
        "expected non-empty {}",
        uart_o.display()
    );
}

#[test]
fn build_freestanding_emit_c_and_invalid_flag_combinations() {
    let tmp = McpTempDir::new("build_freestanding_c");
    let root = repo_root();
    let ex_06 = root.join("spec/examples/valid/06_kernel_uart.faro");
    let c_dir = tmp.path.join("c_out");
    let uart_c = c_dir.join("uart.c");

    let build_c = faro_bin()
        .args([
            "build",
            "--freestanding",
            "--emit=c",
            "--out",
            uart_c.to_str().unwrap(),
            ex_06.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        build_c.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&build_c.stderr)
    );
    assert!(uart_c.is_file(), "missing {}", uart_c.display());
    assert!(
        c_dir.join("faro_rt_freestanding.h").is_file(),
        "missing faro_rt_freestanding.h"
    );
    assert!(
        !c_dir.join("faro_rt.c").exists(),
        "faro_rt.c should not be written in freestanding mode"
    );
    assert!(
        !c_dir.join("faro_rt.h").exists(),
        "faro_rt.h should not be written in freestanding mode"
    );

    let bad_bin = faro_bin()
        .args([
            "build",
            "--freestanding",
            "--emit=bin",
            ex_06.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(bad_bin.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad_bin.stderr).contains("--freestanding"));

    let bad_lib = faro_bin()
        .args([
            "build",
            "--freestanding",
            "--emit=lib",
            ex_06.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(bad_lib.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad_lib.stderr).contains("--freestanding"));

    let bad_wasm = faro_bin()
        .args([
            "build",
            "--freestanding",
            "--emit=wasm",
            ex_06.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(bad_wasm.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad_wasm.stderr).contains("--freestanding"));

    let bad_header = faro_bin()
        .args([
            "build",
            "--freestanding",
            "--emit=c",
            "--header",
            c_dir.join("uart.h").to_str().unwrap(),
            "--out",
            uart_c.to_str().unwrap(),
            ex_06.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(bad_header.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad_header.stderr).contains("--header"));
}

#[test]
fn build_hosted_emit_obj_produces_object_file() {
    let tmp = McpTempDir::new("build_hosted_obj");
    let src = tmp.write(
        "hosted.faro",
        "pub fn double(x: u64) -> u64 { return x * 2 }\n",
    );
    let obj_path = tmp.path.join("hosted.o");
    let out = faro_bin()
        .args([
            "build",
            "--emit=obj",
            "--out",
            obj_path.to_str().unwrap(),
            src.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(obj_path.is_file(), "missing {}", obj_path.display());
    assert!(fs::metadata(&obj_path).unwrap().len() > 0);
}

#[test]
fn test_tier3_proves_09_verify_find_json() {
    let find_path = repo_root().join("spec/examples/valid/09_verify_find.faro");
    let out = faro_bin()
        .args(["test", "--tier3", "--json", find_path.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed = parse_json(String::from_utf8(out.stdout).unwrap().trim()).expect("valid JSON");
    assert_eq!(parsed.get("ok").and_then(Json::as_bool), Some(true));
    let tier3 = parsed
        .get("tier3")
        .and_then(Json::as_array)
        .expect("tier3 array");
    assert_eq!(tier3.len(), 1);
    assert_eq!(tier3[0].get("fn_name").and_then(Json::as_str), Some("find"));
    if faro_verify::z3_available() {
        assert_eq!(
            tier3[0].get("status").and_then(Json::as_str),
            Some("proved")
        );
    } else {
        assert_eq!(
            tier3[0].get("status").and_then(Json::as_str),
            Some("solver_unavailable")
        );
    }
}

#[test]
fn build_verify_elide_omits_contract_traps_for_proven_find() {
    let tmp = McpTempDir::new("build_verify_elide");
    let find_path = repo_root().join("spec/examples/valid/09_verify_find.faro");
    let out_c = tmp.path.join("find.c");
    let out = faro_bin()
        .args([
            "build",
            "--verify-elide",
            "--contracts=all",
            "--emit=c",
            "--out",
            out_c.to_str().unwrap(),
            find_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let c_src = fs::read_to_string(&out_c).expect("read generated find.c");
    if faro_verify::z3_available() {
        assert!(
            !c_src.contains("faro_trap(\"contract\""),
            "expected zero contract traps in proven find.c:\n{c_src}"
        );
    }
}

#[test]
fn fmt_stdout_check_and_in_place_round_trip() {
    let tmp = McpTempDir::new("fmt_round_trip");
    let messy = concat!(
        "pub  struct   Pair<T,U> {\n",
        "first : T ,\n",
        "second:U\n",
        "}\n\n\n",
        "pub fn add( a:u64,b : u64 )->u64{\n",
        "return a+b\n",
        "}\n",
    );
    let expected = concat!(
        "pub struct Pair<T, U> {\n",
        "    first: T,\n",
        "    second: U\n",
        "}\n\n",
        "pub fn add(a: u64, b: u64) -> u64 {\n",
        "    return a + b\n",
        "}\n",
    );
    let file = tmp.write("messy.faro", messy);

    // `--stdout` prints canonical output without modifying the file.
    let stdout_out = faro_bin()
        .args(["fmt", "--stdout", file.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(
        stdout_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&stdout_out.stderr)
    );
    assert_eq!(String::from_utf8(stdout_out.stdout).unwrap(), expected);
    assert_eq!(fs::read_to_string(&file).unwrap(), messy);

    // `--check` exits 1 and reports the file path on stderr before formatting.
    let check_before = faro_bin()
        .args(["fmt", "--check", file.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(check_before.status.code(), Some(1));
    let check_stderr = String::from_utf8(check_before.stderr).unwrap();
    assert!(
        check_stderr.contains(file.to_str().unwrap()),
        "expected file path in stderr, got: {check_stderr}"
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), messy);

    // Default in-place `faro fmt` exits 0 and rewrites the file canonically.
    let fmt_in_place = faro_bin()
        .args(["fmt", file.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(
        fmt_in_place.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&fmt_in_place.stderr)
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), expected);

    // `--check` exits 0 once formatted.
    let check_after = faro_bin()
        .args(["fmt", "--check", file.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(
        check_after.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&check_after.stderr)
    );
}

#[test]
fn fmt_rejects_syntax_errors_without_modifying_file_and_invalid_flags() {
    let tmp = McpTempDir::new("fmt_errors");
    let invalid_src = "pub fn broken( -> u64 { return 1 }\n";
    let bad_file = tmp.write("broken.faro", invalid_src);
    let good_file = tmp.write("good.faro", "pub fn ok( )->u64{return 1}\n");
    let empty_dir = tmp.path.join("empty_dir");
    fs::create_dir_all(&empty_dir).unwrap();

    // Syntax error exits 1 and leaves both files untouched.
    let err_out = faro_bin()
        .args([
            "fmt",
            bad_file.to_str().unwrap(),
            good_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(err_out.status.code(), Some(1));
    assert!(!err_out.stderr.is_empty());
    assert_eq!(fs::read_to_string(&bad_file).unwrap(), invalid_src);
    assert_eq!(
        fs::read_to_string(&good_file).unwrap(),
        "pub fn ok( )->u64{return 1}\n"
    );

    // Invalid CLI flag combinations & usage errors all exit 2.
    for args in [
        vec!["fmt", "--check", "--stdout", good_file.to_str().unwrap()],
        vec![
            "fmt",
            "--stdout",
            bad_file.to_str().unwrap(),
            good_file.to_str().unwrap(),
        ],
        vec!["fmt", "--bogus", good_file.to_str().unwrap()],
        vec!["fmt"],
        vec!["fmt", "/nonexistent/does_not_exist.faro"],
        vec!["fmt", empty_dir.to_str().unwrap()],
    ] {
        let out = faro_bin().args(&args).output().unwrap();
        assert_eq!(
            out.status.code(),
            Some(2),
            "expected exit 2 for {:?}, got {:?}, stderr: {}",
            args,
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

fn run_in_dir(dir: &Path, args: &[&str]) -> std::process::Output {
    faro_bin()
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run faro command")
}

fn assert_ok_in_dir(dir: &Path, args: &[&str]) -> std::process::Output {
    let out = run_in_dir(dir, args);
    assert_eq!(
        out.status.code(),
        Some(0),
        "expected exit 0 for {:?} in {}, stdout:\n{}\nstderr:\n{}",
        args,
        dir.display(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

#[test]
fn init_bin_lib_and_freestanding_projects_check_fmt_test_and_build() {
    let tmp = McpTempDir::new("init_projects");

    // 1. Binary package
    let bin_dir = tmp.path.join("bin_proj");
    let init_bin = faro_bin()
        .args([
            "init",
            "--bin",
            "--name",
            "demo_bin",
            bin_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        init_bin.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&init_bin.stderr)
    );
    let bin_stdout = String::from_utf8(init_bin.stdout).unwrap();
    assert!(
        bin_stdout.contains("Initialized Faro bin package `demo_bin`"),
        "{bin_stdout}"
    );

    assert_ok_in_dir(&bin_dir, &["check"]);
    assert_ok_in_dir(&bin_dir, &["fmt", "--check"]);
    assert_ok_in_dir(&bin_dir, &["run"]);
    assert_ok_in_dir(&bin_dir, &["test"]);
    assert_ok_in_dir(&bin_dir, &["test", "--backend=c11"]);
    assert_ok_in_dir(&bin_dir, &["build"]);

    let built_bin = bin_dir.join("dist").join("demo_bin");
    assert!(built_bin.is_file(), "missing {}", built_bin.display());
    let bin_exec = Command::new(&built_bin).output().unwrap();
    assert_eq!(bin_exec.status.code(), Some(0));

    // 2. Library package
    let lib_dir = tmp.path.join("lib_proj");
    let init_lib = faro_bin()
        .args([
            "init",
            "--lib",
            "--name",
            "demo_lib",
            lib_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        init_lib.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&init_lib.stderr)
    );
    assert!(String::from_utf8(init_lib.stdout)
        .unwrap()
        .contains("Initialized Faro lib package `demo_lib`"));

    assert_ok_in_dir(&lib_dir, &["check"]);
    assert_ok_in_dir(&lib_dir, &["audit"]);
    assert_ok_in_dir(&lib_dir, &["fmt", "--check"]);
    assert_ok_in_dir(&lib_dir, &["test"]);
    assert_ok_in_dir(&lib_dir, &["build"]);

    let lib_archive = lib_dir.join("dist").join("libdemo_lib.a");
    let lib_header = lib_dir.join("dist").join("demo_lib.h");
    assert!(lib_archive.is_file(), "missing {}", lib_archive.display());
    assert!(lib_header.is_file(), "missing {}", lib_header.display());

    // 3. Freestanding package
    let bare_dir = tmp.path.join("bare_proj");
    let init_bare = faro_bin()
        .args([
            "init",
            "--freestanding",
            "--name",
            "demo_bare",
            bare_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        init_bare.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&init_bare.stderr)
    );
    assert!(String::from_utf8(init_bare.stdout)
        .unwrap()
        .contains("Initialized Faro freestanding package `demo_bare`"));

    assert_ok_in_dir(&bare_dir, &["check"]);
    assert_ok_in_dir(&bare_dir, &["fmt", "--check"]);
    assert_ok_in_dir(&bare_dir, &["build"]);

    let bare_obj = bare_dir.join("dist").join("demo_bare.o");
    assert!(bare_obj.is_file(), "missing {}", bare_obj.display());
    assert!(fs::metadata(&bare_obj).unwrap().len() > 0);
}

#[test]
fn multi_package_path_dependency_check_test_and_build() {
    let tmp = McpTempDir::new("multi_pkg_deps");

    tmp.write(
        "pkg_math/faro.toml",
        "[package]\nname = \"pkg_math\"\nversion = \"0.1.0\"\nkind = \"lib\"\n",
    );
    // Intentionally leave extra spacing in pkg_math to verify `faro fmt --check` in pkg_app
    // does not silently reformat or fail on dependency directories.
    tmp.write(
        "pkg_math/src/lib.faro",
        "pub fn square(x: i64) -> i64 {  return x * x  }\n",
    );

    tmp.write(
        "pkg_app/faro.toml",
        "[package]\nname = \"pkg_app\"\nversion = \"0.1.0\"\nkind = \"bin\"\n\n[dependencies]\npkg_math = { path = \"../pkg_math\" }\n",
    );
    tmp.write(
        "pkg_app/src/main.faro",
        "pub fn main() {\n    assert(square(7) == 49)\n}\n",
    );
    tmp.write(
        "pkg_app/tests/app_test.faro",
        "@test\nfn test_square() {\n    assert(square(7) == 49)\n}\n",
    );

    let app_dir = tmp.path.join("pkg_app");
    let app_src_dir = app_dir.join("src");
    let built_bin = app_dir.join("dist").join("pkg_app");

    for cwd in [&app_dir, &app_src_dir] {
        let _ = fs::remove_file(&built_bin);
        assert_ok_in_dir(cwd, &["check"]);
        assert_ok_in_dir(cwd, &["fmt", "--check"]);
        assert_ok_in_dir(cwd, &["run"]);
        assert_ok_in_dir(cwd, &["test"]);
        assert_ok_in_dir(cwd, &["test", "--backend=c11"]);
        assert_ok_in_dir(cwd, &["build"]);

        assert!(built_bin.is_file(), "missing {}", built_bin.display());
        let exec_out = Command::new(&built_bin).output().unwrap();
        assert_eq!(exec_out.status.code(), Some(0));
    }

    // Conflicting init kind flags exit 2.
    let conflict = faro_bin()
        .args([
            "init",
            "--bin",
            "--lib",
            tmp.path.join("x").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(conflict.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&conflict.stderr).contains("Usage:"));

    // Initializing twice in the same directory exits 1.
    let dup_dir = tmp.path.join("dup_init");
    assert_eq!(
        faro_bin()
            .args(["init", dup_dir.to_str().unwrap()])
            .output()
            .unwrap()
            .status
            .code(),
        Some(0)
    );
    let second = faro_bin()
        .args(["init", dup_dir.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(second.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&second.stderr).contains("error:"));

    // Invalid manifest in cwd exits 1 (not 2) on zero-arg check.
    tmp.write("bad_pkg/faro.toml", "[unknown]\nfoo = \"bar\"\n");
    let bad_check = run_in_dir(&tmp.path.join("bad_pkg"), &["check"]);
    assert_eq!(bad_check.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&bad_check.stderr).contains("error:"));
}

fn encode_lsp_message(body: &str) -> Vec<u8> {
    format!("Content-Length: {}\r\n\r\n{}", body.len(), body).into_bytes()
}

fn decode_lsp_stdout(bytes: &[u8]) -> Vec<Json> {
    let mut frames = Vec::new();
    let mut pos = 0;
    while pos < bytes.len() {
        let rest = &bytes[pos..];
        let header_end = rest
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("expected Content-Length header separator");
        let headers = std::str::from_utf8(&rest[..header_end]).unwrap();
        let len = headers
            .split("\r\n")
            .find_map(|line| line.strip_prefix("Content-Length:"))
            .map(|v| v.trim().parse::<usize>().unwrap())
            .expect("Content-Length header");
        let body_start = pos + header_end + 4;
        let body_end = body_start + len;
        let body_str = std::str::from_utf8(&bytes[body_start..body_end]).unwrap();
        frames.push(parse_json(body_str).expect("valid LSP JSON payload"));
        pos = body_end;
    }
    frames
}

#[test]
fn lsp_stdio_subprocess_handles_initialize_shutdown_exit_and_help() {
    let help = faro_bin().arg("--help").output().unwrap();
    assert_eq!(help.status.code(), Some(0));
    let help_stdout = String::from_utf8_lossy(&help.stdout);
    assert!(help_stdout.contains("faro lsp"), "{help_stdout}");

    let mut payload = Vec::new();
    payload.extend(encode_lsp_message(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{}}}"#,
    ));
    payload.extend(encode_lsp_message(
        r#"{"jsonrpc":"2.0","id":2,"method":"shutdown","params":null}"#,
    ));
    payload.extend(encode_lsp_message(
        r#"{"jsonrpc":"2.0","method":"exit","params":null}"#,
    ));

    let mut child = faro_bin()
        .arg("lsp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn faro lsp");
    let mut stdin = child.stdin.take().expect("piped stdin");
    let output = std::thread::scope(|s| {
        s.spawn(move || {
            stdin.write_all(&payload).expect("write LSP payload");
            stdin.flush().expect("flush LSP payload");
            drop(stdin);
        });
        child.wait_with_output().expect("wait for faro lsp")
    });

    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());

    let responses = decode_lsp_stdout(&output.stdout);
    assert_eq!(responses.len(), 2, "responses: {responses:?}");
    assert_eq!(responses[0].get("id").and_then(Json::as_i64), Some(1));
    let init_res = responses[0].get("result").unwrap();
    assert_eq!(
        init_res
            .get("serverInfo")
            .and_then(|s| s.get("name"))
            .and_then(Json::as_str),
        Some("faro-lsp")
    );
    assert_eq!(
        init_res
            .get("capabilities")
            .and_then(|c| c.get("textDocumentSync"))
            .and_then(Json::as_i64),
        Some(1)
    );
    assert_eq!(responses[1].get("id").and_then(Json::as_i64), Some(2));
    assert_eq!(responses[1].get("result"), Some(&Json::Null));
}

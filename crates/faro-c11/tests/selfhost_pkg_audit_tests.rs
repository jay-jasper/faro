use std::collections::BTreeSet;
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
        let path = std::env::temp_dir().join(format!("faro_selfhost_m4_{label}_{pid}_{seq}"));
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

fn build_selfhost_bin(manifest_rel: &str, exe_name: &str, work_dir: &Path) -> PathBuf {
    let root = repo_root();
    let manifest_path = root.join(manifest_rel);
    let proj =
        resolve_project(&manifest_path).unwrap_or_else(|e| panic!("resolve {manifest_rel}: {e}"));

    let src_paths = proj.all_src_files();
    assert!(
        !src_paths.is_empty(),
        "expected source files in {manifest_rel}"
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
        "unexpected check diagnostics for {manifest_rel}: {:?}",
        checked.diagnostics
    );
    let mir = lower_workspace(&checked).unwrap_or_else(|e| panic!("lower {manifest_rel}: {e}"));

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
    .unwrap_or_else(|e| panic!("emit_c11 for {manifest_rel}: {e}"));

    write_runtime_files(work_dir).expect("write_runtime_files");
    let c_path = work_dir.join(format!("{exe_name}.c"));
    let exe_path = work_dir.join(exe_name);
    fs::write(&c_path, &emitted.c_source).expect("write generated C");
    compile_c11_exe(&c_path, &exe_path, &pedantic_cc())
        .unwrap_or_else(|e| panic!("compile {exe_name}: {e}"));
    exe_path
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

fn extract_json_str(line: &str, key: &str) -> String {
    let pattern = format!("\"{key}\":\"");
    let start = line
        .find(&pattern)
        .unwrap_or_else(|| panic!("missing string key `{key}` in JSON line: {line}"))
        + pattern.len();
    let rest = &line[start..];
    let end = rest
        .find('"')
        .unwrap_or_else(|| panic!("unterminated string for `{key}` in `{line}`"));
    rest[..end].to_string()
}

fn extract_json_str_array(line: &str, key: &str) -> Vec<String> {
    let pattern = format!("\"{key}\":[");
    let start = line
        .find(&pattern)
        .unwrap_or_else(|| panic!("missing array key `{key}` in JSON line: {line}"))
        + pattern.len();
    let rest = &line[start..];
    let end = rest
        .find(']')
        .unwrap_or_else(|| panic!("unterminated array for `{key}` in `{line}`"));
    let inner = rest[..end].trim();
    if inner.is_empty() {
        return Vec::new();
    }
    inner
        .split(',')
        .map(|s| {
            let trimmed = s.trim();
            assert!(
                trimmed.starts_with('"') && trimmed.ends_with('"'),
                "expected string item in array `{key}`: {trimmed}"
            );
            trimmed[1..trimmed.len() - 1].to_string()
        })
        .collect()
}

#[test]
fn selfhost_faro_pkg_differential_verification_and_zero_leaks() {
    let root = repo_root();
    let dir = TempTestDir::new("pkg");
    let exe_path = build_selfhost_bin(
        "selfhost/faro_pkg/faro.toml",
        "faro_pkg_selfhost",
        &dir.path,
    );

    let manifests = [
        "selfhost/faro_diag/faro.toml",
        "selfhost/faro_fmt/faro.toml",
        "selfhost/faro_syntax/faro.toml",
        "selfhost/faro_check/faro.toml",
        "selfhost/faro_pkg/faro.toml",
        "selfhost/faro_audit/faro.toml",
    ];

    for rel_manifest in &manifests {
        let abs_manifest = root.join(rel_manifest);
        let rust_proj = resolve_project(&abs_manifest)
            .unwrap_or_else(|e| panic!("Rust resolve_project failed on {rel_manifest}: {e}"));
        let mut expected_order: Vec<String> = rust_proj
            .deps_topo
            .iter()
            .map(|d| d.manifest.name.clone())
            .collect();
        expected_order.push(rust_proj.root_pkg.manifest.name.clone());

        // Test both relative (from repo_root) and absolute manifest paths
        for arg_path in [PathBuf::from(rel_manifest), abs_manifest.clone()] {
            let out = Command::new(&exe_path)
                .current_dir(&root)
                .arg(&arg_path)
                .output()
                .unwrap_or_else(|e| panic!("run faro_pkg_selfhost on {}: {e}", arg_path.display()));
            assert_eq!(
                out.status.code(),
                Some(0),
                "faro_pkg_selfhost failed on {} (exit {:?}):\nstdout:\n{}\nstderr:\n{}",
                arg_path.display(),
                out.status.code(),
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(
                !stderr.contains("faro leak check failed"),
                "leak check triggered on {}: {stderr}",
                arg_path.display()
            );

            let line = String::from_utf8(out.stdout).expect("UTF-8 stdout");
            let line = line.trim();
            assert!(extract_json_bool(line, "ok"), "{line}");
            assert_eq!(
                extract_json_str(line, "root"),
                rust_proj.root_pkg.manifest.name
            );
            assert_eq!(
                extract_json_str(line, "kind"),
                rust_proj.root_pkg.manifest.kind.as_str()
            );
            assert_eq!(extract_json_str_array(line, "order"), expected_order);
        }
    }

    // Diamond dependency deduplication parity: top -> left, right; left -> leaf; right -> leaf
    let diamond_dir = dir.path.join("diamond");
    for (pkg, deps) in [
        ("leaf", ""),
        ("left", "[dependencies]\nleaf = { path = \"../leaf\" }\n"),
        ("right", "[dependencies]\nleaf = { path = \"../leaf\" }\n"),
        (
            "top",
            "[dependencies]\nleft = { path = \"../left\" }\nright = { path = \"../right\" }\n",
        ),
    ] {
        let pdir = diamond_dir.join(pkg);
        fs::create_dir_all(&pdir).expect("create diamond pkg dir");
        fs::write(
            pdir.join("faro.toml"),
            format!("[package]\nname = \"{pkg}\"\nversion = \"0.1.0\"\nkind = \"lib\"\n{deps}"),
        )
        .expect("write diamond manifest");
    }
    let top_manifest = diamond_dir.join("top/faro.toml");
    let rust_diamond = resolve_project(&top_manifest).expect("Rust resolve diamond");
    let mut rust_diamond_order: Vec<String> = rust_diamond
        .deps_topo
        .iter()
        .map(|d| d.manifest.name.clone())
        .collect();
    rust_diamond_order.push(rust_diamond.root_pkg.manifest.name.clone());
    assert_eq!(rust_diamond_order, vec!["leaf", "left", "right", "top"]);

    let sh_diamond = Command::new(&exe_path)
        .arg(&top_manifest)
        .output()
        .expect("run diamond resolve");
    assert_eq!(sh_diamond.status.code(), Some(0));
    assert!(!String::from_utf8_lossy(&sh_diamond.stderr).contains("faro leak check failed"));
    let diamond_line = String::from_utf8(sh_diamond.stdout).expect("UTF-8 stdout");
    assert_eq!(
        extract_json_str_array(diamond_line.trim(), "order"),
        rust_diamond_order
    );

    // Cyclic dependency detection parity: cycle_a -> ../cycle_b -> ../cycle_a
    let cycle_dir = dir.path.join("cycle");
    fs::create_dir_all(cycle_dir.join("cycle_a")).expect("create cycle_a");
    fs::create_dir_all(cycle_dir.join("cycle_b")).expect("create cycle_b");
    let cycle_a_manifest = cycle_dir.join("cycle_a/faro.toml");
    fs::write(
        &cycle_a_manifest,
        "[package]\nname = \"cycle_a\"\nversion = \"0.1.0\"\nkind = \"lib\"\n\n[dependencies]\ncycle_b = { path = \"../cycle_b\" }\n",
    )
    .expect("write cycle_a");
    fs::write(
        cycle_dir.join("cycle_b/faro.toml"),
        "[package]\nname = \"cycle_b\"\nversion = \"0.1.0\"\nkind = \"lib\"\n\n[dependencies]\ncycle_a = { path = \"../cycle_a\" }\n",
    )
    .expect("write cycle_b");

    let rust_cycle = resolve_project(&cycle_a_manifest)
        .expect_err("Rust resolve_project must reject dependency cycle");
    assert!(
        rust_cycle.contains("cycle"),
        "expected cycle message in Rust error: {rust_cycle}"
    );

    let sh_cycle = Command::new(&exe_path)
        .arg(&cycle_a_manifest)
        .output()
        .expect("run faro_pkg_selfhost on cycle");
    assert_eq!(
        sh_cycle.status.code(),
        Some(1),
        "expected exit 1 on cycle, got {:?}, stdout={}, stderr={}",
        sh_cycle.status.code(),
        String::from_utf8_lossy(&sh_cycle.stdout),
        String::from_utf8_lossy(&sh_cycle.stderr)
    );
    let cycle_stderr = String::from_utf8_lossy(&sh_cycle.stderr);
    assert!(
        !cycle_stderr.contains("faro leak check failed"),
        "unexpected leak on cycle: {cycle_stderr}"
    );
    let cycle_out = String::from_utf8(sh_cycle.stdout).expect("UTF-8 cycle stdout");
    assert!(cycle_out.trim().starts_with("{\"ok\":false,\"diags\":["));
    assert!(
        cycle_out.contains("E_PKG_CYCLE"),
        "expected E_PKG_CYCLE in {cycle_out}"
    );

    // Usage errors -> exit 2
    let no_args = Command::new(&exe_path).output().expect("run no args");
    assert_eq!(no_args.status.code(), Some(2));
}

#[test]
fn selfhost_faro_audit_differential_verification_and_zero_leaks() {
    let root = repo_root();
    let dir = TempTestDir::new("audit");
    let exe_path = build_selfhost_bin(
        "selfhost/faro_audit/faro.toml",
        "faro_audit_selfhost",
        &dir.path,
    );

    let mut targets: Vec<PathBuf> = fs::read_dir(root.join("spec/examples/valid"))
        .expect("read spec/examples/valid")
        .map(|e| e.expect("dir entry").path())
        .filter(|p| p.is_file() && p.extension().and_then(|s| s.to_str()) == Some("faro"))
        .collect();
    targets.sort();
    assert_eq!(targets.len(), 10, "expected 10 spec/examples/valid/*.faro");
    targets.push(root.join("selfhost/faro_audit/src/audit.faro"));

    // Run --batch twice to confirm deterministic JSON output + zero leaks
    let batch1 = Command::new(&exe_path)
        .arg("--batch")
        .args(&targets)
        .output()
        .expect("run faro_audit_selfhost --batch (1)");
    assert_eq!(
        batch1.status.code(),
        Some(0),
        "faro_audit_selfhost --batch failed (exit {:?}):\nstdout:\n{}\nstderr:\n{}",
        batch1.status.code(),
        String::from_utf8_lossy(&batch1.stdout),
        String::from_utf8_lossy(&batch1.stderr)
    );
    let stderr1 = String::from_utf8_lossy(&batch1.stderr);
    assert!(
        !stderr1.contains("faro leak check failed"),
        "leak check triggered in audit batch:\n{stderr1}"
    );

    let batch2 = Command::new(&exe_path)
        .arg("--batch")
        .args(&targets)
        .output()
        .expect("run faro_audit_selfhost --batch (2)");
    assert_eq!(batch2.status.code(), Some(0));
    assert_eq!(
        batch1.stdout, batch2.stdout,
        "faro_audit_selfhost --batch output must be deterministic"
    );

    let stdout_str = String::from_utf8(batch1.stdout).expect("UTF-8 stdout from --batch");
    let lines: Vec<&str> = stdout_str.lines().collect();
    assert_eq!(lines.len(), targets.len());

    for (path, line) in targets.iter().zip(lines.iter()) {
        let rel = path
            .strip_prefix(&root)
            .unwrap_or(path)
            .to_string_lossy()
            .to_string();
        let src = fs::read_to_string(path).unwrap_or_else(|e| panic!("read {rel}: {e}"));
        let parsed = faro_syntax::parse_file(&rel, &src);
        assert!(
            parsed.diagnostics.is_empty(),
            "Rust parse_file failed on {rel}: {:?}",
            parsed.diagnostics
        );

        let mut expected_total_fns: usize = 0;
        let mut expected_pub_fns: usize = 0;
        let mut expected_contracted_fns: usize = 0;
        let mut expected_caps: BTreeSet<String> = BTreeSet::new();

        for item in &parsed.file.items {
            match &item.kind {
                ItemKind::Fn(f) => {
                    expected_total_fns += 1;
                    if item.is_pub {
                        expected_pub_fns += 1;
                    }
                    if f.contract.is_some() {
                        expected_contracted_fns += 1;
                    }
                    for cap_path in &f.sig.uses {
                        if let Some(cname) = cap_path.segments.last() {
                            expected_caps.insert(cname.clone());
                        }
                    }
                }
                ItemKind::Extern(ext) => {
                    for sig in &ext.sigs {
                        expected_total_fns += 1;
                        if item.is_pub {
                            expected_pub_fns += 1;
                        }
                        for cap_path in &sig.uses {
                            if let Some(cname) = cap_path.segments.last() {
                                expected_caps.insert(cname.clone());
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        let expected_caps_vec: Vec<String> = expected_caps.into_iter().collect();

        assert!(
            extract_json_bool(line, "ok"),
            "selfhost auditor reported error on {rel}: {line}"
        );
        assert_eq!(
            extract_json_usize(line, "total_fns"),
            expected_total_fns,
            "total_fns mismatch on {rel}: {line}"
        );
        assert_eq!(
            extract_json_usize(line, "pub_fns"),
            expected_pub_fns,
            "pub_fns mismatch on {rel}: {line}"
        );
        assert_eq!(
            extract_json_usize(line, "contracted_fns"),
            expected_contracted_fns,
            "contracted_fns mismatch on {rel}: {line}"
        );
        assert_eq!(
            extract_json_str_array(line, "caps"),
            expected_caps_vec,
            "caps mismatch on {rel}: {line}"
        );
    }

    // Single-file self-audit check on selfhost/faro_audit/src/audit.faro
    let self_audit_file = root.join("selfhost/faro_audit/src/audit.faro");
    let single = Command::new(&exe_path)
        .arg(&self_audit_file)
        .output()
        .expect("run single-file self-audit");
    assert_eq!(single.status.code(), Some(0));
    assert!(!String::from_utf8_lossy(&single.stderr).contains("faro leak check failed"));
    let single_line = String::from_utf8(single.stdout).expect("UTF-8 single stdout");
    let single_line = single_line.trim();
    assert!(extract_json_bool(single_line, "ok"));
    assert_eq!(extract_json_usize(single_line, "pub_fns"), 1);
    assert_eq!(
        extract_json_str_array(single_line, "caps"),
        vec!["Alloc".to_string()]
    );

    // Invalid syntax -> exit 1 + E_SYNTAX + 0 leaks
    let bad_file = dir.path.join("bad_syntax.faro");
    fs::write(&bad_file, "pub fn broken( { return 1 }\n").expect("write bad syntax");
    let bad_run = Command::new(&exe_path)
        .arg(&bad_file)
        .output()
        .expect("run bad syntax");
    assert_eq!(bad_run.status.code(), Some(1));
    assert!(!String::from_utf8_lossy(&bad_run.stderr).contains("faro leak check failed"));
    let bad_out = String::from_utf8(bad_run.stdout).expect("UTF-8 bad stdout");
    assert!(bad_out.trim().starts_with("{\"ok\":false,\"diags\":["));
    assert!(bad_out.contains("E_SYNTAX"));

    // Usage errors -> exit 2
    let no_args = Command::new(&exe_path).output().expect("run no args");
    assert_eq!(no_args.status.code(), Some(2));
    let empty_batch = Command::new(&exe_path)
        .arg("--batch")
        .output()
        .expect("run empty --batch");
    assert_eq!(empty_batch.status.code(), Some(2));
}

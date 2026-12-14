use faro_check::{check_workspace_detailed, SourceFile};
use faro_mir::{lower_workspace, Interpreter, RuntimeConfig};
use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .to_path_buf()
}

const PHASE0B_PROBLEMS: [&str; 30] = [
    "b01_uart_tx_driver",
    "b02_gpio_pin_ctrl",
    "b03_timer_compare",
    "b04_spi_shift_reg",
    "b05_dma_ring_desc",
    "b06_irq_mask_ack",
    "b07_watchdog_feeder",
    "a01_binary_search_verified",
    "a02_rle_codec",
    "a03_csv_field_count",
    "a04_http_status_line",
    "a05_bounded_ring_buf",
    "a06_topo_ready_count",
    "a07_interval_overlap",
    "a08_bracket_balance",
    "s01_order_service_db",
    "s02_ledger_transfer_atomic",
    "s03_rate_limiter_clock",
    "s04_cache_aside_service",
    "s05_retry_backoff_rpc",
    "s06_task_scope_fanout",
    "s07_circuit_breaker",
    "s08_unique_lease_guard",
    "v01_counter_panel",
    "v02_login_validation",
    "v03_todo_filter_view",
    "v04_step_wizard",
    "v05_cart_totals",
    "v06_settings_dirty_reset",
    "v07_tab_banner_view",
];

fn extract_manifest_ids(manifest_text: &str) -> Vec<String> {
    let mut ids = Vec::new();
    for line in manifest_text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("\"id\":") {
            let val = rest.trim().trim_end_matches(',').trim();
            if val.starts_with('"') && val.ends_with('"') && val.len() >= 2 {
                ids.push(val[1..val.len() - 1].to_string());
            }
        }
    }
    ids
}

#[test]
fn all_30_phase0b_references_and_hidden_tests_compile_and_pass() {
    let root = repo_root();
    let manifest_path = root.join("bench/phase0b/manifest.json");
    let manifest_src = fs::read_to_string(&manifest_path)
        .unwrap_or_else(|e| panic!("failed reading {}: {e}", manifest_path.display()));
    let manifest_ids = extract_manifest_ids(&manifest_src);
    let expected_ids: Vec<String> = PHASE0B_PROBLEMS.iter().map(|s| (*s).to_string()).collect();
    assert_eq!(
        manifest_ids, expected_ids,
        "manifest.json problem IDs must match PHASE0B_PROBLEMS"
    );

    for id in PHASE0B_PROBLEMS {
        let ref_rel = format!("bench/phase0b/references/faro/{id}.faro");
        let test_rel = format!("bench/phase0b/tests/{id}_test.faro");
        let ref_src = fs::read_to_string(root.join(&ref_rel))
            .unwrap_or_else(|e| panic!("failed reading {ref_rel}: {e}"));
        let test_src = fs::read_to_string(root.join(&test_rel))
            .unwrap_or_else(|e| panic!("failed reading {test_rel}: {e}"));

        let files = [
            SourceFile {
                name: ref_rel.clone(),
                content: ref_src,
            },
            SourceFile {
                name: test_rel.clone(),
                content: test_src,
            },
        ];
        let checked = check_workspace_detailed(&files);
        assert!(
            checked.diagnostics.is_empty(),
            "frontend diagnostics on {id}: {:#?}",
            checked.diagnostics
        );

        let program = lower_workspace(&checked)
            .unwrap_or_else(|err| panic!("MIR lowering failed on {id}: {err}"));
        let mut interp = Interpreter::new(program, RuntimeConfig::default());
        let report = interp.run_tests(None);
        assert!(report.ok, "tests failed on {id}: {report:#?}");
        assert_eq!(report.failed, 0, "failed tests on {id}: {report:#?}");
        assert!(
            report.passed >= 2,
            "expected >= 2 passing @tests on {id}, got {}: {report:#?}",
            report.passed
        );
    }
}

use faro_check::SourceFile;
use faro_verify::{verify_workspace, VerifyConfig, VerifyStatus};
use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .to_path_buf()
}

const CORE_CONTRACT_PROBLEMS: [&str; 6] = [
    "a01_binary_search_verified",
    "a05_bounded_ring_buf",
    "a07_interval_overlap",
    "s02_ledger_transfer_atomic",
    "s03_rate_limiter_clock",
    "s07_circuit_breaker",
];

#[test]
fn all_core_contract_phase0b_problems_pass_verify_with_at_least_80_pct_kill_rate() {
    let root = repo_root();
    let cfg = VerifyConfig::default();

    for id in CORE_CONTRACT_PROBLEMS {
        let ref_rel = format!("bench/phase0b/references/faro/{id}.faro");
        let test_rel = format!("bench/phase0b/tests/{id}_test.faro");
        let ref_src = fs::read_to_string(root.join(&ref_rel))
            .unwrap_or_else(|e| panic!("failed reading {ref_rel}: {e}"));
        let test_src = fs::read_to_string(root.join(&test_rel))
            .unwrap_or_else(|e| panic!("failed reading {test_rel}: {e}"));

        let files = [
            SourceFile {
                name: ref_rel,
                content: ref_src,
            },
            SourceFile {
                name: test_rel,
                content: test_src,
            },
        ];

        let report = verify_workspace(&files, None, &cfg);
        assert!(
            report.diagnostics.is_empty(),
            "diagnostics on {id}: {:#?}",
            report.diagnostics
        );
        assert!(report.ok, "verify_workspace failed on {id}: {report:#?}");
        assert!(
            !report.results.is_empty(),
            "expected contracted functions on {id}"
        );

        for res in &report.results {
            assert_eq!(
                res.status,
                VerifyStatus::Passed,
                "expected VerifyStatus::Passed on {id}::{}: {res:#?}",
                res.fn_name
            );
            let mut_report = res
                .mutation
                .as_ref()
                .unwrap_or_else(|| panic!("expected mutation report on {id}::{}", res.fn_name));
            assert!(
                mut_report.kill_rate_pct >= 80,
                "expected kill_rate_pct >= 80 on {id}::{}, got {}%: {mut_report:#?}",
                res.fn_name,
                mut_report.kill_rate_pct
            );
        }
    }
}

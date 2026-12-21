import contextlib
import io
import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

REPO_ROOT = Path(__file__).resolve().parents[2]

import bench_report  # noqa: E402


def _write_jsonl(path: Path, records: list[dict]) -> None:
    path.write_text(
        "".join(json.dumps(rec) + "\n" for rec in records),
        encoding="utf-8",
    )


class TestBenchReport(unittest.TestCase):
    def test_analyze_source_counts_loc_tokens_bytes_and_markers(self) -> None:
        faro_src = (
            "// Comment with uses [ and contract { and unsafe\n"
            "\n"
            "pub fn foo() uses [Hardware, Alloc]\n"
            "contract {\n"
            "    require true\n"
            "} {\n"
            "    let x = 1\n"
            "}\n"
        )
        faro_metrics = bench_report.analyze_source(faro_src, "faro")
        self.assertEqual(faro_metrics["code_loc"], 6)
        self.assertGreater(faro_metrics["tokens"], 0)
        self.assertEqual(faro_metrics["bytes"], len(faro_src.encode("utf-8")))
        self.assertEqual(faro_metrics["uses_count"], 1)
        self.assertEqual(faro_metrics["contract_count"], 1)
        self.assertEqual(faro_metrics["unsafe_count"], 0)

        rust_src = (
            "#![forbid(unsafe_code)]\n"
            "// unsafe in comment should not count\n"
            "pub fn bar() {\n"
            "    unsafe { }\n"
            "}\n"
        )
        rust_metrics = bench_report.analyze_source(rust_src, "rust")
        self.assertEqual(rust_metrics["code_loc"], 4)
        self.assertEqual(rust_metrics["unsafe_count"], 1)
        self.assertEqual(rust_metrics["uses_count"], 0)
        self.assertEqual(rust_metrics["contract_count"], 0)

    def test_repo_baseline_metrics_collect_all_phase0a_and_phase0b_pairs(self) -> None:
        report = bench_report.build_report_data(repo_root=REPO_ROOT)

        p0a = report["phase0a_baseline"]
        self.assertEqual(p0a["overall"]["task_count"], 15)
        self.assertEqual(len(p0a["tasks"]), 15)
        self.assertEqual(set(p0a["by_category"].keys()), {"parsers", "graphs", "ui"})
        for task in p0a["tasks"]:
            self.assertGreater(task["faro"]["code_loc"], 0)
            self.assertGreater(task["faro"]["tokens"], 0)
            self.assertGreater(task["faro"]["bytes"], 0)
            self.assertGreater(task["rust"]["code_loc"], 0)
            self.assertGreater(task["rust"]["tokens"], 0)
            self.assertGreater(task["rust"]["bytes"], 0)

        p0b = report["phase0b_baseline"]
        self.assertEqual(p0b["overall"]["task_count"], 30)
        self.assertEqual(len(p0b["tasks"]), 30)
        self.assertEqual(
            set(p0b["by_category"].keys()),
            {"algorithms", "bare_metal", "services", "ui"},
        )
        self.assertGreater(p0b["overall"]["faro"]["contract_count"], 0)
        self.assertGreater(p0b["overall"]["rust"]["unsafe_count"], 0)
        for task in p0b["tasks"]:
            self.assertGreater(task["faro"]["code_loc"], 0)
            self.assertGreater(task["faro"]["tokens"], 0)
            self.assertGreater(task["rust"]["code_loc"], 0)
            self.assertGreater(task["rust"]["tokens"], 0)

        audit = report["audit_study"]
        self.assertEqual(audit["overall"]["module_count"], 4)
        self.assertEqual(audit["overall"]["total_defects"], 11)
        self.assertGreater(audit["overall"]["faro"]["code_loc"], 0)
        self.assertGreater(audit["overall"]["rust"]["code_loc"], 0)

    def test_synthetic_phase0a_and_phase0b_jsonl_ingestion(self) -> None:
        p0a_trials = [
            # model-a / faro: 3 trials -> 1 pass@1 (0 turns), 1 pass@2 (2 turns), 1 fail (max_rounds=3 -> penalized 4)
            {
                "problem_id": "p01_kv_lexer",
                "category": "parsers",
                "lang": "faro",
                "model": "model-a",
                "max_rounds": 3,
                "passed": True,
                "passed_round": 0,
                "repair_rounds": 0,
                "penalized_repair_rounds": 0,
                "rounds": [{"round": 0, "ok": True, "error_codes": []}],
            },
            {
                "problem_id": "g01_directed_weighted_graph",
                "category": "graphs",
                "lang": "faro",
                "model": "model-a",
                "max_rounds": 3,
                "passed": True,
                "passed_round": 2,
                "repair_rounds": 2,
                "penalized_repair_rounds": 2,
                "rounds": [
                    {"round": 0, "ok": False, "error_codes": ["E_OWN_001"]},
                    {"round": 1, "ok": False, "error_codes": ["E_OWN_001", "E_CAP_002"]},
                    {"round": 2, "ok": True, "error_codes": []},
                ],
            },
            {
                "problem_id": "u01_login_form",
                "category": "ui",
                "lang": "faro",
                "model": "model-a",
                "max_rounds": 3,
                "passed": False,
                "passed_round": None,
                "repair_rounds": None,
                "penalized_repair_rounds": 4,
                "rounds": [
                    {"round": 0, "ok": False, "error_codes": ["E_CAP_002"]},
                    {"round": 1, "ok": False, "error_codes": ["E_TYP_003"]},
                ],
            },
            # model-a / rust: 2 trials -> 1 pass@1, 1 pass@2 (1 turn)
            {
                "problem_id": "p01_kv_lexer",
                "category": "parsers",
                "lang": "rust",
                "model": "model-a",
                "max_rounds": 3,
                "passed": True,
                "passed_round": 0,
                "repair_rounds": 0,
                "penalized_repair_rounds": 0,
                "rounds": [{"round": 0, "ok": True, "error_codes": []}],
            },
            {
                "problem_id": "g01_directed_weighted_graph",
                "category": "graphs",
                "lang": "rust",
                "model": "model-a",
                "max_rounds": 3,
                "passed": True,
                "passed_round": 1,
                "repair_rounds": 1,
                "penalized_repair_rounds": 1,
                "rounds": [
                    {"round": 0, "ok": False, "error_codes": ["E0382"]},
                    {"round": 1, "ok": True, "error_codes": []},
                ],
            },
        ]

        p0b_trials = [
            {
                "problem_id": "b01_uart_tx_driver",
                "category": "bare_metal",
                "lang": "faro",
                "model": "model-b",
                "max_rounds": 3,
                "passed": True,
                "passed_round": 0,
                "repair_rounds": 0,
                "penalized_repair_rounds": 0,
                "estimated_tokens": 1000,
                "rounds": [{"round": 0, "ok": True, "error_codes": []}],
            },
            {
                "problem_id": "a01_binary_search_verified",
                "category": "algorithms",
                "lang": "faro",
                "model": "model-b",
                "max_rounds": 3,
                "passed": True,
                "passed_round": 1,
                "repair_rounds": 1,
                "penalized_repair_rounds": 1,
                "estimated_tokens": 1500,
                "rounds": [
                    {"round": 0, "ok": False, "error_codes": ["E_VER_001"]},
                    {"round": 1, "ok": True, "error_codes": []},
                ],
            },
            {
                "problem_id": "a02_rle_codec",
                "category": "algorithms",
                "lang": "faro",
                "model": "model-b",
                "max_rounds": 3,
                "passed": False,
                "passed_round": None,
                "repair_rounds": None,
                "penalized_repair_rounds": 4,
                "estimated_tokens": 2000,
                "rounds": [
                    {"round": 0, "ok": False, "error_codes": ["E_VER_001"]},
                ],
            },
            {
                "problem_id": "b01_uart_tx_driver",
                "category": "bare_metal",
                "lang": "rust",
                "model": "model-b",
                "max_rounds": 3,
                "passed": False,
                "passed_round": None,
                "repair_rounds": None,
                "penalized_repair_rounds": 4,
                "estimated_tokens": 1800,
                "rounds": [
                    {"round": 0, "ok": False, "error_codes": ["E0133"]},
                ],
            },
        ]

        with tempfile.TemporaryDirectory() as tmpdir:
            tmp = Path(tmpdir)
            p0a_path = tmp / "phase0a.jsonl"
            p0b_path = tmp / "phase0b.jsonl"
            _write_jsonl(p0a_path, p0a_trials)
            _write_jsonl(p0b_path, p0b_trials)

            report = bench_report.build_report_data(
                repo_root=REPO_ROOT,
                phase0a_jsonl=p0a_path,
                phase0b_jsonl=p0b_path,
            )

        live_p0a = report["live_eval"]["phase0a"]
        faro_a = live_p0a["by_model_lang"]["model-a"]["faro"]
        self.assertEqual(faro_a["total_trials"], 3)
        self.assertAlmostEqual(faro_a["pass_at_1"], 1 / 3)
        self.assertAlmostEqual(faro_a["final_pass_rate"], 2 / 3)
        self.assertAlmostEqual(faro_a["mean_repair_turns_passed"], 1.0)
        self.assertAlmostEqual(faro_a["mean_repair_turns_penalized"], 2.0)
        self.assertEqual(
            faro_a["top_diagnostics"],
            [
                {"code": "E_CAP_002", "count": 2},
                {"code": "E_OWN_001", "count": 2},
                {"code": "E_TYP_003", "count": 1},
            ],
        )

        rust_a = live_p0a["by_model_lang"]["model-a"]["rust"]
        self.assertAlmostEqual(rust_a["pass_at_1"], 0.5)
        self.assertAlmostEqual(rust_a["final_pass_rate"], 1.0)
        self.assertAlmostEqual(rust_a["mean_repair_turns_passed"], 0.5)
        self.assertAlmostEqual(rust_a["mean_repair_turns_penalized"], 0.5)

        live_p0b = report["live_eval"]["phase0b"]
        faro_b = live_p0b["by_model_lang"]["model-b"]["faro"]
        self.assertEqual(faro_b["total_trials"], 3)
        self.assertAlmostEqual(faro_b["pass_at_1"], 1 / 3)
        self.assertAlmostEqual(faro_b["final_pass_rate"], 2 / 3)
        self.assertAlmostEqual(faro_b["mean_repair_turns_passed"], 0.5)
        self.assertAlmostEqual(faro_b["mean_repair_turns_penalized"], 5 / 3)

        alg_b = live_p0b["by_model_lang_category"]["model-b"]["faro"]["algorithms"]
        self.assertEqual(alg_b["total_trials"], 2)
        self.assertAlmostEqual(alg_b["pass_at_1"], 0.0)
        self.assertAlmostEqual(alg_b["final_pass_rate"], 0.5)
        self.assertAlmostEqual(alg_b["mean_repair_turns_passed"], 1.0)
        self.assertAlmostEqual(alg_b["mean_repair_turns_penalized"], 2.5)

        bm_rust_b = live_p0b["by_model_lang_category"]["model-b"]["rust"]["bare_metal"]
        self.assertEqual(bm_rust_b["total_trials"], 1)
        self.assertAlmostEqual(bm_rust_b["final_pass_rate"], 0.0)
        self.assertIsNone(bm_rust_b["mean_repair_turns_passed"])
        self.assertAlmostEqual(bm_rust_b["mean_repair_turns_penalized"], 4.0)

        md = bench_report.render_markdown_report(report)
        self.assertIn("### Phase 0a Live Results (Per Model & Language)", md)
        self.assertIn("### Phase 0b Live Results (Per Model & Language)", md)
        self.assertIn("#### Phase 0b Breakdown by Category", md)
        self.assertIn("`model-a`", md)
        self.assertIn("`model-b`", md)
        self.assertIn("`E_CAP_002`", md)
        self.assertIn("`E_VER_001`", md)

    def test_markdown_renderer_baseline_only_contains_all_sections_and_commands(self) -> None:
        report = bench_report.build_report_data(repo_root=REPO_ROOT)
        md = bench_report.render_markdown_report(report)

        for expected in (
            "# Phase 0a & Phase 0b Empirical Benchmark Report",
            "## Executive Summary (Reference Baseline)",
            "## Phase 0a Reference Baseline (15 Tasks: Faro vs Rust)",
            "## Phase 0b Reference Baseline (30 Tasks: Faro vs Rust)",
            "## Human Audit Study Kit Summary (`bench/audit_study/`)",
            "## Live LLM Evaluation",
            "Reference baseline only (no live LLM JSONL provided)",
            "tools/phase0a/eval_runner.py --provider gemini",
            "tools/phase0a/eval_runner.py --provider openai",
            "tools/phase0a/eval_runner.py --provider anthropic",
            "tools/phase0b/eval_runner.py --provider gemini",
            "tools/bench_report.py --phase0a-jsonl",
            "`p01_kv_lexer`",
            "`u05_cart_checkout_form`",
            "`b01_uart_tx_driver`",
            "`v07_tab_banner_view`",
            "`01_uart_driver`",
        ):
            self.assertIn(expected, md)

    def test_cli_json_and_out_flags(self) -> None:
        with tempfile.TemporaryDirectory() as tmpdir:
            tmp = Path(tmpdir)
            out_md = tmp / "nested" / "report.md"

            stdout_buf = io.StringIO()
            with contextlib.redirect_stdout(stdout_buf):
                rc = bench_report.main(
                    ["--repo-root", str(REPO_ROOT), "--out", str(out_md), "--json"]
                )
            self.assertEqual(rc, 0)
            self.assertTrue(out_md.is_file())
            md_text = out_md.read_text(encoding="utf-8")
            self.assertIn("## Phase 0a Reference Baseline", md_text)

            parsed = json.loads(stdout_buf.getvalue())
            self.assertEqual(parsed["phase0a_baseline"]["overall"]["task_count"], 15)
            self.assertEqual(parsed["phase0b_baseline"]["overall"]["task_count"], 30)
            self.assertEqual(parsed["audit_study"]["overall"]["module_count"], 4)
            self.assertIsNone(parsed["live_eval"]["phase0a"])
            self.assertIsNone(parsed["live_eval"]["phase0b"])


if __name__ == "__main__":
    unittest.main()

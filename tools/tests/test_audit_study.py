import contextlib
import io
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

REPO_ROOT = Path(__file__).resolve().parents[2]
DEFECTS_PATH = REPO_ROOT / "bench" / "audit_study" / "defects.json"

from audit_study.score_study import (  # noqa: E402
    ensure_faro_binary,
    main,
    render_markdown,
    score_study,
    verify_kit,
)


def _load_defects() -> dict:
    return json.loads(DEFECTS_PATH.read_text(encoding="utf-8"))


def _build_complete_submissions(
    defects_spec: dict,
    *,
    faro_reviewers: int = 3,
    control_reviewers: int = 3,
    faro_seconds: float = 40.0,
    control_seconds: float = 100.0,
    faro_detect_all: bool = True,
    control_detect_all: bool = False,
    wrong_4q_for_first_faro: int = 0,
    four_q_seconds: float = 45.0,
) -> list[dict]:
    submissions: list[dict] = []
    modules = defects_spec["modules"]

    for r_idx in range(faro_reviewers):
        reviewer_id = f"faro_rev_{r_idx + 1}"
        for m_idx, mod in enumerate(modules):
            mod_defects = [d["id"] for d in mod["defects"]]
            detected = mod_defects if faro_detect_all else mod_defects[:1]
            fq = json.loads(json.dumps(mod["factual_four_questions"]))
            if r_idx == 0 and m_idx < wrong_4q_for_first_faro:
                fq["alloc"] = not fq["alloc"]
                fq["has_unsafe"] = not fq["has_unsafe"]
            submissions.append(
                {
                    "reviewer_id": reviewer_id,
                    "group": "faro_audit",
                    "module_id": mod["id"],
                    "detected_defects": detected,
                    "review_seconds": faro_seconds,
                    "four_questions": fq,
                    "four_question_seconds": four_q_seconds,
                }
            )

    for r_idx in range(control_reviewers):
        reviewer_id = f"ctrl_rev_{r_idx + 1}"
        for mod in modules:
            mod_defects = [d["id"] for d in mod["defects"]]
            detected = mod_defects if control_detect_all else mod_defects[:2]
            submissions.append(
                {
                    "reviewer_id": reviewer_id,
                    "group": "control",
                    "module_id": mod["id"],
                    "detected_defects": detected,
                    "review_seconds": control_seconds,
                }
            )

    return submissions


class TestAuditStudyKit(unittest.TestCase):
    def test_verify_kit_passes(self) -> None:
        errors = verify_kit(REPO_ROOT)
        self.assertEqual(errors, [], f"Expected clean verify_kit, got: {errors}")

    def test_defects_json_structure(self) -> None:
        spec = _load_defects()
        self.assertEqual(spec["version"], "audit-study-v1")
        self.assertEqual(len(spec["modules"]), 4)
        total = sum(len(m["defects"]) for m in spec["modules"])
        self.assertGreaterEqual(total, 10)
        for mod in spec["modules"]:
            self.assertTrue(2 <= len(mod["defects"]) <= 3)

    def test_verify_kit_detects_missing_or_mismatched_spec(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp_root = Path(tmp)
            errors = verify_kit(tmp_root)
            self.assertTrue(errors)

    def test_score_study_pass(self) -> None:
        spec = _load_defects()
        subs = _build_complete_submissions(spec)
        report = score_study(subs, spec)
        self.assertEqual(report["verdict"], "PASS")
        self.assertEqual(report["reasons"], [])
        self.assertEqual(report["total_reviewers"], 6)
        self.assertEqual(report["faro_audit"]["reviewer_count"], 3)
        self.assertEqual(report["control"]["reviewer_count"], 3)
        self.assertAlmostEqual(report["time_ratio_vs_control"], 0.40)
        self.assertAlmostEqual(report["faro_audit"]["four_question_accuracy"], 1.0)
        self.assertTrue(report["gates"]["min_reviewers"]["passed"])
        self.assertTrue(report["gates"]["defect_detection"]["passed"])
        self.assertTrue(report["gates"]["time_ratio_vs_control"]["passed"])
        self.assertTrue(report["gates"]["four_question_accuracy"]["passed"])

    def test_score_study_fail_detection_rate(self) -> None:
        spec = _load_defects()
        subs = _build_complete_submissions(
            spec,
            faro_detect_all=False,
            control_detect_all=True,
        )
        report = score_study(subs, spec)
        self.assertEqual(report["verdict"], "FAIL")
        self.assertFalse(report["gates"]["defect_detection"]["passed"])
        self.assertTrue(any("detection rate" in r for r in report["reasons"]))

    def test_score_study_fail_time_ratio(self) -> None:
        spec = _load_defects()
        subs = _build_complete_submissions(
            spec,
            faro_seconds=60.0,
            control_seconds=100.0,
        )
        report = score_study(subs, spec)
        self.assertEqual(report["verdict"], "FAIL")
        self.assertAlmostEqual(report["time_ratio_vs_control"], 0.60)
        self.assertFalse(report["gates"]["time_ratio_vs_control"]["passed"])
        self.assertTrue(any("time_ratio_vs_control" in r for r in report["reasons"]))

    def test_score_study_fail_four_question_accuracy(self) -> None:
        spec = _load_defects()
        subs = _build_complete_submissions(
            spec,
            wrong_4q_for_first_faro=3,
        )
        report = score_study(subs, spec)
        self.assertEqual(report["verdict"], "FAIL")
        self.assertLess(report["faro_audit"]["four_question_accuracy"], 0.95)
        self.assertFalse(report["gates"]["four_question_accuracy"]["passed"])
        self.assertTrue(any("four_question_accuracy" in r for r in report["reasons"]))

    def test_score_study_fail_four_question_timeout_over_60s(self) -> None:
        spec = _load_defects()
        subs = _build_complete_submissions(spec, four_q_seconds=75.0)
        report = score_study(subs, spec)
        self.assertEqual(report["verdict"], "FAIL")
        self.assertAlmostEqual(report["faro_audit"]["four_question_accuracy"], 0.0)
        self.assertFalse(report["gates"]["four_question_accuracy"]["passed"])

    def test_score_study_incomplete_fewer_than_6_reviewers(self) -> None:
        spec = _load_defects()
        subs = _build_complete_submissions(
            spec,
            faro_reviewers=2,
            control_reviewers=2,
        )
        report = score_study(subs, spec)
        self.assertEqual(report["verdict"], "INCOMPLETE")
        self.assertEqual(report["total_reviewers"], 4)
        self.assertFalse(report["gates"]["min_reviewers"]["passed"])
        self.assertTrue(any("below required minimum 6" in r for r in report["reasons"]))

    def test_score_study_incomplete_missing_group(self) -> None:
        spec = _load_defects()
        subs = _build_complete_submissions(
            spec,
            faro_reviewers=6,
            control_reviewers=0,
        )
        report = score_study(subs, spec)
        self.assertEqual(report["verdict"], "INCOMPLETE")
        self.assertTrue(any("Missing reviewers in control" in r for r in report["reasons"]))

    def test_render_markdown_and_cli(self) -> None:
        spec = _load_defects()
        subs = _build_complete_submissions(spec, faro_seconds=65.0, control_seconds=100.0)
        report = score_study(subs, spec)
        md = render_markdown(report)
        self.assertIn("# Faro §12.3 Human Audit Study Report", md)
        self.assertIn("**Verdict:** `FAIL`", md)
        self.assertIn("faro_audit", md)
        self.assertIn("control", md)
        self.assertIn("## Reasons", md)

        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            jsonl_path = tmp_path / "submissions.jsonl"
            out_md = tmp_path / "report.md"
            out_json = tmp_path / "report.json"
            jsonl_path.write_text(
                "\n".join(json.dumps(s) for s in subs) + "\n",
                encoding="utf-8",
            )
            with contextlib.redirect_stdout(io.StringIO()):
                rc = main(
                    [
                        "--submissions",
                        str(jsonl_path),
                        "--defects",
                        str(DEFECTS_PATH),
                        "--out-md",
                        str(out_md),
                        "--out-json",
                        str(out_json),
                    ]
                )
            self.assertEqual(rc, 0)
            self.assertTrue(out_md.is_file())
            self.assertTrue(out_json.is_file())
            loaded = json.loads(out_json.read_text(encoding="utf-8"))
            self.assertEqual(loaded["verdict"], "FAIL")

    def test_duplicate_reviewer_module_deduplicated(self) -> None:
        spec = _load_defects()
        uart_mod = spec["modules"][0]
        subs = [
            {
                "reviewer_id": "faro_1",
                "group": "faro_audit",
                "module_id": uart_mod["id"],
                "detected_defects": [uart_mod["defects"][0]["id"]],
                "review_seconds": 30.0,
                "four_questions": uart_mod["factual_four_questions"],
            },
            {
                "reviewer_id": "faro_1",
                "group": "faro_audit",
                "module_id": uart_mod["id"],
                "detected_defects": [d["id"] for d in uart_mod["defects"]],
                "review_seconds": 90.0,
                "four_questions": uart_mod["factual_four_questions"],
            },
            {
                "reviewer_id": "ctrl_1",
                "group": "control",
                "module_id": uart_mod["id"],
                "detected_defects": [uart_mod["defects"][0]["id"]],
                "review_seconds": 100.0,
            },
        ]
        report = score_study(subs, spec)
        self.assertAlmostEqual(
            report["faro_audit"]["mean_defect_detection_rate"],
            1.0 / len(uart_mod["defects"]),
        )
        self.assertAlmostEqual(report["faro_audit"]["mean_review_seconds"], 30.0)
        self.assertEqual(report["faro_audit"]["four_question_total"], 4)

    def test_unknown_module_id_rejected(self) -> None:
        spec = _load_defects()
        subs = [
            {
                "reviewer_id": "faro_1",
                "group": "faro_audit",
                "module_id": "99_nonexistent_module",
                "detected_defects": [],
                "review_seconds": 25.0,
            }
        ]
        with self.assertRaises(ValueError):
            score_study(subs, spec)

    def test_null_review_seconds_and_partial_four_questions(self) -> None:
        spec = _load_defects()
        all_defect_ids = [
            d["id"] for mod in spec["modules"] for d in mod["defects"]
        ]
        subs = [
            {
                "reviewer_id": "faro_1",
                "group": "faro_audit",
                "review_seconds": None,
                "detected_defects": all_defect_ids,
                "four_questions": {
                    "01_uart_driver": spec["modules"][0]["factual_four_questions"],
                },
            },
            {
                "reviewer_id": "faro_2",
                "group": "faro_audit",
                "review_seconds": None,
                "modules": {
                    "01_uart_driver": {
                        "detected_defects": [spec["modules"][0]["defects"][0]["id"]],
                        "four_questions": spec["modules"][0]["factual_four_questions"],
                    }
                },
            },
            {
                "reviewer_id": "ctrl_1",
                "group": "control",
                "review_seconds": None,
                "modules": [
                    {
                        "module_id": "01_uart_driver",
                        "detected_defects": [],
                    }
                ],
            },
        ]
        report = score_study(subs, spec)
        # faro_1 detected all 11 defects across all 4 modules even though four_questions only had 01_uart_driver;
        # faro_2 detected 1 of 3 defects in 01_uart_driver => mean = (1.0 + 1/3) / 2 = 2/3.
        self.assertAlmostEqual(
            report["faro_audit"]["mean_defect_detection_rate"],
            (1.0 + 1.0 / 3.0) / 2.0,
        )
        self.assertIsNone(report["faro_audit"]["mean_review_seconds"])
        self.assertEqual(report["faro_audit"]["four_question_correct"], 8)
        self.assertEqual(report["faro_audit"]["four_question_total"], 8)

    def test_non_list_four_questions_values_treated_as_wrong(self) -> None:
        spec = _load_defects()
        # Use 01_uart_driver where error_variants is [] and external_caps is ["Alloc", "Hardware"]
        uart_mod = spec["modules"][0]
        subs = [
            {
                "reviewer_id": "faro_1",
                "group": "faro_audit",
                "module_id": uart_mod["id"],
                "detected_defects": [],
                "review_seconds": 30.0,
                "four_questions": {
                    "alloc": True,
                    "suspends": False,
                    "external_caps": "Alloc",
                    "with_bindings": None,
                    "error_variants": 123,
                    "has_unsafe": True,
                },
            },
            {
                "reviewer_id": "faro_2",
                "group": "faro_audit",
                "module_id": uart_mod["id"],
                "detected_defects": [],
                "review_seconds": 30.0,
                "four_questions": {
                    "alloc": True,
                    "suspends": False,
                    "external_caps": [["Alloc"], {"cap": "Hardware"}],
                    "with_bindings": None,
                    "error_variants": [{"err": "Bad"}],
                    "has_unsafe": True,
                },
            },
        ]
        report = score_study(subs, spec)
        # Q1 (alloc+suspends) and Q4 (has_unsafe) pass per reviewer (2+2=4); Q2 and Q3 fail without crashing
        self.assertEqual(report["faro_audit"]["four_question_correct"], 4)
        self.assertEqual(report["faro_audit"]["four_question_total"], 8)

    def test_complete_study_missing_timing_or_4q_is_incomplete(self) -> None:
        spec = _load_defects()
        subs_no_timing = _build_complete_submissions(spec)
        for sub in subs_no_timing:
            sub["review_seconds"] = None
        rep_no_timing = score_study(subs_no_timing, spec)
        self.assertEqual(rep_no_timing["verdict"], "INCOMPLETE")
        self.assertIsNone(rep_no_timing["time_ratio_vs_control"])
        self.assertIsNone(rep_no_timing["gates"]["time_ratio_vs_control"]["passed"])
        self.assertTrue(
            any("review_seconds" in r for r in rep_no_timing["reasons"]),
            rep_no_timing["reasons"],
        )

        subs_no_4q = _build_complete_submissions(spec)
        for sub in subs_no_4q:
            sub.pop("four_questions", None)
        rep_no_4q = score_study(subs_no_4q, spec)
        self.assertEqual(rep_no_4q["verdict"], "INCOMPLETE")
        self.assertIsNone(rep_no_4q["faro_audit"]["four_question_accuracy"])
        self.assertIsNone(rep_no_4q["gates"]["four_question_accuracy"]["passed"])
        self.assertTrue(
            any("four_questions" in r for r in rep_no_4q["reasons"]),
            rep_no_4q["reasons"],
        )

    def test_ensure_faro_binary_strips_rustflags_on_build(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp_root = Path(tmp)
            bin_path = tmp_root / "target" / "debug" / "faro"

            def fake_run(cmd, cwd=None, env=None, timeout=None, check=None):
                self.assertEqual(cmd, ["cargo", "build", "--locked", "-p", "faro-cli"])
                self.assertNotIn("RUSTFLAGS", env)
                self.assertNotIn("CARGO_ENCODED_RUSTFLAGS", env)
                self.assertEqual(timeout, 60)
                bin_path.parent.mkdir(parents=True, exist_ok=True)
                bin_path.write_text("#!/bin/sh\n", encoding="utf-8")

            with patch.dict(
                os.environ,
                {"RUSTFLAGS": "-D warnings", "CARGO_ENCODED_RUSTFLAGS": "-D\x1fwarnings"},
            ):
                with patch("audit_study.score_study.subprocess.run", side_effect=fake_run):
                    resolved = ensure_faro_binary(tmp_root)
            self.assertEqual(resolved, bin_path)


if __name__ == "__main__":
    unittest.main()

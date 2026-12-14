import contextlib
import io
import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

REPO_ROOT = Path(__file__).resolve().parents[2]
DEFECTS_PATH = REPO_ROOT / "bench" / "audit_study" / "defects.json"

from audit_study.score_study import main, render_markdown, score_study, verify_kit  # noqa: E402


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


if __name__ == "__main__":
    unittest.main()

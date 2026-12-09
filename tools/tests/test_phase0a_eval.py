import io
import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

REPO_ROOT = Path(__file__).resolve().parents[2]
PHASE0A_DIR = REPO_ROOT / "bench" / "phase0a"
MANIFEST_PATH = PHASE0A_DIR / "manifest.json"

from phase0a import eval_runner, gate_report, verify_suite
from phase0a.checker import CheckOutcome
from phase0a.eval_runner import (
    AnthropicProvider,
    GeminiProvider,
    MockProvider,
    OpenAICompatProvider,
    Provider,
    ReferenceProvider,
    build_problem_prompt,
    build_system_prompt,
    extract_code_block,
    run_eval,
    run_trial,
)
from phase0a.gate_report import compute_gate_report, render_markdown


def _load_manifest() -> dict:
    return json.loads(MANIFEST_PATH.read_text(encoding="utf-8"))


def _make_trial(
    problem_id: str,
    category: str,
    lang: str,
    passed: bool,
    repair_rounds: int | None,
    *,
    model: str = "test-model",
    sample_idx: int = 0,
    max_rounds: int = 3,
    rounds: list[dict] | None = None,
    workarounds: list[dict] | None = None,
) -> dict:
    penalized = repair_rounds if passed and repair_rounds is not None else max_rounds + 1
    if rounds is None:
        rounds = []
        total_r = repair_rounds + 1 if passed and repair_rounds is not None else max_rounds + 1
        for idx in range(total_r):
            ok = passed and idx == repair_rounds
            rounds.append(
                {
                    "round": idx,
                    "elapsed_ms": 10,
                    "ok": ok,
                    "compiler_ok": ok,
                    "compliance_errors": [],
                    "error_codes": [] if ok else ["E_TEST"],
                    "verified_patch_count": 0,
                    "total_patch_count": 0,
                }
            )
    return {
        "problem_id": problem_id,
        "category": category,
        "lang": lang,
        "model": model,
        "sample_idx": sample_idx,
        "max_rounds": max_rounds,
        "passed": passed,
        "passed_round": repair_rounds if passed else None,
        "repair_rounds": repair_rounds if passed else None,
        "penalized_repair_rounds": penalized,
        "rounds": rounds,
        "workarounds": workarounds or [],
    }


class TestExtractCodeBlock(unittest.TestCase):
    def test_extracts_faro_rust_rs_generic_and_raw(self):
        faro_resp = "Here is the code:\n```faro\npub fn main() -> u64 { return 1 }\n```\nDone."
        self.assertEqual(
            extract_code_block(faro_resp, "faro"),
            "pub fn main() -> u64 { return 1 }",
        )

        rust_resp = "```rust\npub fn main() -> u64 { 1 }\n```"
        self.assertEqual(
            extract_code_block(rust_resp, "rust"),
            "pub fn main() -> u64 { 1 }",
        )

        rs_resp = "Explanation\n```rs\npub fn foo() {}\n```\n"
        self.assertEqual(extract_code_block(rs_resp, "rust"), "pub fn foo() {}")

        generic_resp = "```\npub fn bar() {}\n```"
        self.assertEqual(extract_code_block(generic_resp, "faro"), "pub fn bar() {}")

        raw_resp = "\n  pub fn raw() {}  \n"
        self.assertEqual(extract_code_block(raw_resp, "faro"), "pub fn raw() {}")

    def test_prefers_target_language_fence_over_other_fences(self):
        resp = (
            "Example:\n```text\nnot code\n```\n"
            "Solution:\n```faro\npub fn ok() -> u64 { return 42 }\n```\n"
        )
        self.assertEqual(
            extract_code_block(resp, "faro"),
            "pub fn ok() -> u64 { return 42 }",
        )

    def test_extracts_case_insensitive_rust_and_fence_metadata(self):
        resp = "```Rust,no_run\npub fn main() {}\n```"
        self.assertEqual(extract_code_block(resp, "rust"), "pub fn main() {}")
        self.assertEqual(extract_code_block(resp, "Rust"), "pub fn main() {}")

        spaced = "```rs ignore\npub fn helper() {}\n```"
        self.assertEqual(extract_code_block(spaced, "rust"), "pub fn helper() {}")

        empty_info = "```   \npub fn generic() {}\n```"
        self.assertEqual(extract_code_block(empty_info, "rust"), "pub fn generic() {}")


class TestPromptsAndProviders(unittest.TestCase):
    def test_build_system_prompt(self):
        faro_sys = build_system_prompt(REPO_ROOT, "faro")
        self.assertIn("view struct", faro_sys)
        self.assertIn("Std", faro_sys)

        rust_sys = build_system_prompt(REPO_ROOT, "rust")
        self.assertIn("faro_rust_baseline", rust_sys)

        with self.assertRaises(ValueError):
            build_system_prompt(REPO_ROOT, "python")

    def test_reference_provider_returns_gold_solutions(self):
        manifest = _load_manifest()
        prob = manifest["problems"][0]
        prov = ReferenceProvider(PHASE0A_DIR, manifest)

        faro_sys = build_system_prompt(REPO_ROOT, "faro")
        faro_prompt = build_problem_prompt(prob, PHASE0A_DIR, "faro")
        faro_out = prov.generate(
            faro_sys,
            [{"role": "user", "content": faro_prompt}],
            "reference",
        )
        expected_faro = (PHASE0A_DIR / prob["faro_reference"]).read_text(encoding="utf-8").strip()
        self.assertEqual(extract_code_block(faro_out, "faro"), expected_faro)

        rust_sys = build_system_prompt(REPO_ROOT, "rust")
        rust_prompt = build_problem_prompt(prob, PHASE0A_DIR, "rust")
        rust_out = prov.generate(
            rust_sys,
            [{"role": "user", "content": rust_prompt}],
            "reference",
        )
        expected_rust = (PHASE0A_DIR / prob["rust_reference"]).read_text(encoding="utf-8").strip()
        self.assertEqual(extract_code_block(rust_out, "rust"), expected_rust)

    def test_http_providers_request_format_with_mocked_urlopen(self):
        class _FakeResponse:
            def __init__(self, payload: dict):
                self._body = json.dumps(payload).encode("utf-8")

            def read(self) -> bytes:
                return self._body

            def __enter__(self):
                return self

            def __exit__(self, exc_type, exc, tb):
                return False

        captured: list[tuple[str, dict, dict]] = []

        def fake_urlopen(req, timeout=0):
            body = json.loads(req.data.decode("utf-8"))
            headers = {k.lower(): v for k, v in req.header_items()}
            captured.append((req.full_url, headers, body))
            if "chat/completions" in req.full_url:
                return _FakeResponse({"choices": [{"message": {"content": "openai-ok"}}]})
            if "anthropic.com" in req.full_url:
                return _FakeResponse({"content": [{"type": "text", "text": "anthropic-ok"}]})
            return _FakeResponse(
                {"candidates": [{"content": {"parts": [{"text": "gemini-ok"}]}}]}
            )

        with patch("phase0a.eval_runner.urllib.request.urlopen", side_effect=fake_urlopen):
            oa = OpenAICompatProvider(api_key="sk-test", base_url="https://example.test/v1")
            self.assertEqual(
                oa.generate("sys", [{"role": "user", "content": "hi"}], "gpt-x"),
                "openai-ok",
            )
            self.assertEqual(captured[-1][0], "https://example.test/v1/chat/completions")
            self.assertEqual(captured[-1][1]["authorization"], "Bearer sk-test")
            self.assertEqual(captured[-1][2]["messages"][0], {"role": "system", "content": "sys"})

            ant = AnthropicProvider(api_key="ant-test")
            self.assertEqual(
                ant.generate("sys", [{"role": "user", "content": "hi"}], "claude-x"),
                "anthropic-ok",
            )
            self.assertEqual(captured[-1][0], "https://api.anthropic.com/v1/messages")
            self.assertEqual(captured[-1][1]["x-api-key"], "ant-test")
            self.assertEqual(captured[-1][2]["system"], "sys")

            gem = GeminiProvider(api_key="gem-test")
            self.assertEqual(
                gem.generate(
                    "sys",
                    [
                        {"role": "user", "content": "hi"},
                        {"role": "assistant", "content": "prev"},
                        {"role": "user", "content": "fix"},
                    ],
                    "gemini-x",
                ),
                "gemini-ok",
            )
            self.assertIn("models/gemini-x:generateContent", captured[-1][0])
            self.assertEqual(captured[-1][2]["contents"][1]["role"], "model")

    def test_openai_compat_provider_rejects_null_content(self):
        class _FakeResponse:
            def __init__(self, payload: dict):
                self._body = json.dumps(payload).encode("utf-8")

            def read(self) -> bytes:
                return self._body

            def __enter__(self):
                return self

            def __exit__(self, exc_type, exc, tb):
                return False

        with patch(
            "phase0a.eval_runner.urllib.request.urlopen",
            return_value=_FakeResponse({"choices": [{"message": {"content": None}}]}),
        ):
            oa = OpenAICompatProvider(api_key="sk-test", base_url="https://example.test/v1")
            with self.assertRaisesRegex(RuntimeError, "null content"):
                oa.generate("sys", [{"role": "user", "content": "hi"}], "gpt-x")


class TestRunTrialRepairLoop(unittest.TestCase):
    def setUp(self):
        self.manifest = _load_manifest()
        self.prob = self.manifest["problems"][0]  # p01_kv_lexer (parsers)

    def test_pass_on_initial_round_0(self):
        provider = MockProvider(["```faro\npub view struct KvToken { pub key: str }\n```"])

        def checker(src: str, prob: dict) -> CheckOutcome:
            return CheckOutcome(
                ok=True,
                elapsed_ms=8,
                compiler_ok=True,
                compliance_errors=[],
                diagnostics=[],
                raw_feedback="",
            )

        trial = run_trial(
            self.prob,
            "faro",
            "mock-model",
            0,
            provider,
            checker,
            "sys",
            "prompt",
            max_rounds=3,
        )
        self.assertTrue(trial["passed"])
        self.assertEqual(trial["passed_round"], 0)
        self.assertEqual(trial["repair_rounds"], 0)
        self.assertEqual(trial["penalized_repair_rounds"], 0)
        self.assertEqual(len(trial["rounds"]), 1)
        self.assertEqual(len(provider.calls), 1)
        self.assertEqual(trial["workarounds"], [])

    def test_repair_round_1_succeeds_after_missing_inout(self):
        provider = MockProvider(
            [
                "```faro\npub view struct KvToken { pub key: str }\n// broken\n```",
                "```faro\npub view struct KvToken { pub key: str }\n// fixed\n```",
            ]
        )
        outcomes = [
            CheckOutcome(
                ok=False,
                elapsed_ms=12,
                compiler_ok=False,
                compliance_errors=[],
                diagnostics=[
                    {
                        "code": "E_MISSING_INOUT",
                        "severity": "error",
                        "message": "missing inout",
                        "verified_patches": [
                            {"title": "add inout", "verified": True, "edits": []},
                            {"title": "alt patch", "verified": False, "edits": []},
                        ],
                    }
                ],
                raw_feedback='{"ok":false,"diagnostics":[{"code":"E_MISSING_INOUT"}]}',
            ),
            CheckOutcome(
                ok=True,
                elapsed_ms=9,
                compiler_ok=True,
                compliance_errors=[],
                diagnostics=[],
                raw_feedback="",
            ),
        ]
        call_idx = {"i": 0}

        def checker(src: str, prob: dict) -> CheckOutcome:
            out = outcomes[call_idx["i"]]
            call_idx["i"] += 1
            return out

        trial = run_trial(
            self.prob,
            "faro",
            "mock-model",
            2,
            provider,
            checker,
            "sys",
            "prompt",
            max_rounds=3,
        )
        self.assertTrue(trial["passed"])
        self.assertEqual(trial["passed_round"], 1)
        self.assertEqual(trial["repair_rounds"], 1)
        self.assertEqual(trial["penalized_repair_rounds"], 1)
        self.assertEqual(len(trial["rounds"]), 2)
        self.assertEqual(trial["rounds"][0]["error_codes"], ["E_MISSING_INOUT"])
        self.assertEqual(trial["rounds"][0]["verified_patch_count"], 1)
        self.assertEqual(trial["rounds"][0]["total_patch_count"], 2)

        # Verify repair conversation history passed to provider in round 1
        self.assertEqual(len(provider.calls), 2)
        second_msgs = provider.calls[1]["messages"]
        self.assertEqual([m["role"] for m in second_msgs], ["user", "assistant", "user"])
        self.assertIn("E_MISSING_INOUT", second_msgs[2]["content"])

    def test_exhausted_rounds_returns_failed_and_detects_workarounds(self):
        bad_alloc_faro = (
            "```faro\n"
            "pub view struct KvToken { pub key: str, pub value: str }\n"
            "pub fn helper() -> u64 uses [Alloc] { return 1 }\n"
            "```"
        )
        provider = MockProvider([bad_alloc_faro] * 4)

        def checker(src: str, prob: dict) -> CheckOutcome:
            return CheckOutcome(
                ok=False,
                elapsed_ms=11,
                compiler_ok=False,
                compliance_errors=["Forbidden capability `Alloc` used in `uses [...]` clause"],
                diagnostics=[
                    {
                        "code": "E_RUSTISM_REF_BORROW",
                        "severity": "error",
                        "message": "rust borrow",
                        "verified_patches": [],
                    }
                ],
                raw_feedback="E_RUSTISM_REF_BORROW",
            )

        trial = run_trial(
            self.prob,
            "faro",
            "mock-model",
            0,
            provider,
            checker,
            "sys",
            "prompt",
            max_rounds=3,
        )
        self.assertFalse(trial["passed"])
        self.assertIsNone(trial["passed_round"])
        self.assertIsNone(trial["repair_rounds"])
        self.assertEqual(trial["penalized_repair_rounds"], 4)
        self.assertEqual(len(trial["rounds"]), 4)
        self.assertEqual(len(provider.calls), 4)
        self.assertTrue(
            any(w["pattern"] == "redundant_copy" for w in trial["workarounds"]),
            trial["workarounds"],
        )


class TestGateReport(unittest.TestCase):
    def setUp(self):
        self.manifest = _load_manifest()

    def _base_passing_trials(self) -> list[dict]:
        trials: list[dict] = []
        # 15 Faro trials (5 per category), all pass on round 0 or 1, mean penalized = 0.2
        # 10 Rust trials (5 parsers, 5 graphs), mean penalized = 1.0
        for prob in self.manifest["problems"]:
            cat = prob["category"]
            faro_r = 1 if prob["id"].endswith("01") or prob["id"].startswith("p01") else 0
            trials.append(_make_trial(prob["id"], cat, "faro", True, faro_r))
            if cat in ("parsers", "graphs"):
                trials.append(_make_trial(prob["id"], cat, "rust", True, 1))
        return trials

    def test_pass_case_and_markdown_rendering(self):
        trials = self._base_passing_trials()
        report = compute_gate_report(trials, self.manifest)
        self.assertEqual(report["verdict"], "PASS", report["reasons"])
        self.assertEqual(report["gates"]["gate_pass_at_3"]["status"], "PASS")
        self.assertEqual(report["gates"]["gate_repair_rounds_vs_rust"]["status"], "PASS")
        self.assertEqual(report["gates"]["gate_workarounds"]["status"], "PASS")
        self.assertGreaterEqual(report["by_lang"]["faro"]["pass_at_3"], 0.85)

        md = render_markdown(report)
        self.assertIn("PASS", md)
        self.assertIn("parsers", md)
        self.assertIn("graphs", md)
        self.assertIn("ui", md)
        self.assertIn("Workaround", md)

    def test_fail_on_pass_at_3_below_threshold(self):
        trials = self._base_passing_trials()
        # Fail 3 Faro trials -> 12/15 = 0.80 < 0.85
        faro_idxs = [i for i, t in enumerate(trials) if t["lang"] == "faro"][:3]
        for idx in faro_idxs:
            t = trials[idx]
            trials[idx] = _make_trial(t["problem_id"], t["category"], "faro", False, None)

        report = compute_gate_report(trials, self.manifest)
        self.assertEqual(report["verdict"], "FAIL")
        self.assertEqual(report["gates"]["gate_pass_at_3"]["status"], "FAIL")

    def test_fail_on_faro_repair_rounds_exceeding_rust(self):
        trials: list[dict] = []
        for prob in self.manifest["problems"]:
            cat = prob["category"]
            # Faro passes at round 2 (penalized=2), Rust passes at round 0 (penalized=0)
            trials.append(_make_trial(prob["id"], cat, "faro", True, 2))
            if cat in ("parsers", "graphs"):
                trials.append(_make_trial(prob["id"], cat, "rust", True, 0))

        report = compute_gate_report(trials, self.manifest)
        self.assertEqual(report["verdict"], "FAIL")
        self.assertEqual(report["gates"]["gate_repair_rounds_vs_rust"]["status"], "FAIL")

    def test_fail_on_high_workaround_frequency(self):
        trials = self._base_passing_trials()
        # Flag 1 of 5 parser Faro trials = 20% applicable (>= 0.20 threshold) even with 10 clean graph+ui trials
        for t in trials:
            if t["lang"] == "faro" and t["category"] == "parsers":
                t["workarounds"] = [
                    {
                        "rule_family": "§4.4 views",
                        "pattern": "index_bypass_view",
                        "count": 1,
                        "detail": "synthetic",
                    }
                ]
                break

        report = compute_gate_report(trials, self.manifest)
        self.assertEqual(report["verdict"], "FAIL")
        self.assertEqual(report["gates"]["gate_workarounds"]["status"], "FAIL")
        self.assertIn("§4.4 views", report["workaround_summary"]["flagged_families"])
        fam_info = report["workaround_summary"]["by_rule_family"]["§4.4 views"]
        self.assertEqual(fam_info["applicable_trials"], 5)
        self.assertAlmostEqual(fam_info["applicable_frequency"], 0.20)
        self.assertAlmostEqual(fam_info["frequency"], 0.20)
        self.assertAlmostEqual(fam_info["overall_frequency"], 1 / 15)

        md = render_markdown(report)
        self.assertIn("Applicable Freq", md)
        self.assertIn("Overall Freq", md)
        self.assertIn("20.0%", md)
        self.assertIn("6.7%", md)

    def test_applicable_denominators_for_all_workaround_rule_families(self):
        # 1 of 10 parsers+graphs with ownership = 10% (not flagged), 1 of 5 graphs with Store+Handle = 20% (flagged)
        trials = self._base_passing_trials()
        for t in trials:
            if t["lang"] == "faro" and t["category"] == "parsers":
                t["workarounds"] = [
                    {
                        "rule_family": "§4.2/§4.4 ownership",
                        "pattern": "redundant_copy",
                        "count": 1,
                        "detail": "synthetic",
                    }
                ]
                break
        for t in trials:
            if t["lang"] == "faro" and t["category"] == "graphs":
                t["workarounds"] = [
                    {
                        "rule_family": "§4.6 Store+Handle",
                        "pattern": "whole_store_clone",
                        "count": 1,
                        "detail": "synthetic",
                    }
                ]
                break

        report = compute_gate_report(trials, self.manifest)
        by_fam = report["workaround_summary"]["by_rule_family"]
        self.assertEqual(by_fam["§4.2/§4.4 ownership"]["applicable_trials"], 10)
        self.assertAlmostEqual(by_fam["§4.2/§4.4 ownership"]["applicable_frequency"], 0.10)
        self.assertFalse(by_fam["§4.2/§4.4 ownership"]["flagged"])
        self.assertEqual(by_fam["§4.6 Store+Handle"]["applicable_trials"], 5)
        self.assertAlmostEqual(by_fam["§4.6 Store+Handle"]["applicable_frequency"], 0.20)
        self.assertTrue(by_fam["§4.6 Store+Handle"]["flagged"])

    def test_incomplete_when_rust_trials_missing(self):
        trials = [t for t in self._base_passing_trials() if t["lang"] == "faro"]
        report = compute_gate_report(trials, self.manifest)
        self.assertEqual(report["verdict"], "INCOMPLETE")
        self.assertEqual(report["gates"]["gate_repair_rounds_vs_rust"]["status"], "INCOMPLETE")

        # Also INCOMPLETE if parsers Rust exists but graphs Rust is missing
        partial = self._base_passing_trials()
        partial = [t for t in partial if not (t["lang"] == "rust" and t["category"] == "graphs")]
        report2 = compute_gate_report(partial, self.manifest)
        self.assertEqual(report2["verdict"], "INCOMPLETE")
        self.assertEqual(report2["gates"]["gate_repair_rounds_vs_rust"]["status"], "INCOMPLETE")

    def test_incomplete_reason_when_both_faro_and_rust_missing_for_category(self):
        trials = [
            t
            for t in self._base_passing_trials()
            if t["category"] != "graphs"
        ]
        report = compute_gate_report(trials, self.manifest)
        self.assertEqual(report["verdict"], "INCOMPLETE")
        graphs_cmp = report["gates"]["gate_repair_rounds_vs_rust"]["categories"]["graphs"]
        self.assertEqual(graphs_cmp["status"], "INCOMPLETE")
        self.assertTrue(
            any("Faro" in r and "Rust" in r and "graphs" in r for r in report["reasons"]),
            report["reasons"],
        )

    def test_histograms_and_verified_patch_stats(self):
        trials = [
            _make_trial(
                "p01_kv_lexer",
                "parsers",
                "faro",
                True,
                1,
                rounds=[
                    {
                        "round": 0,
                        "elapsed_ms": 12,
                        "ok": False,
                        "compiler_ok": False,
                        "compliance_errors": [],
                        "error_codes": ["E_RUSTISM_REF_BORROW", "E_MISSING_INOUT"],
                        "verified_patch_count": 1,
                        "total_patch_count": 2,
                    },
                    {
                        "round": 1,
                        "elapsed_ms": 10,
                        "ok": True,
                        "compiler_ok": True,
                        "compliance_errors": [],
                        "error_codes": [],
                        "verified_patch_count": 0,
                        "total_patch_count": 0,
                    },
                ],
            ),
            _make_trial("p01_kv_lexer", "parsers", "rust", True, 1),
        ]
        report = compute_gate_report(trials, self.manifest)
        self.assertEqual(report["error_code_histogram"]["E_RUSTISM_REF_BORROW"], 1)
        self.assertEqual(report["error_code_histogram"]["E_MISSING_INOUT"], 1)
        self.assertEqual(report["rustism_histogram"], {"E_RUSTISM_REF_BORROW": 1})
        self.assertEqual(report["verified_patch_stats"]["total_patches"], 2)
        self.assertEqual(report["verified_patch_stats"]["verified_patches"], 1)

        md = render_markdown(report)
        self.assertIn("E_RUSTISM_REF_BORROW", md)


class TestCliAndRunnerSmoke(unittest.TestCase):
    def test_run_eval_defaults_deny_rust_warnings_false(self):
        manifest = _load_manifest()
        prob = manifest["problems"][0]
        rust_ref = (PHASE0A_DIR / prob["rust_reference"]).read_text(encoding="utf-8")
        warn_src = rust_ref + "\nfn _unused_helper() { let unused_var = 1; }\n"
        provider = MockProvider([f"```rust\n{warn_src}\n```"])

        with tempfile.TemporaryDirectory() as tmp:
            trials = run_eval(
                provider=provider,
                models=["mock-model"],
                langs=["rust"],
                problem_ids=["p01_kv_lexer"],
                samples=1,
                max_rounds=0,
                rust_target_dir=Path(tmp),
            )
            self.assertEqual(len(trials), 1)
            self.assertTrue(trials[0]["passed"], trials[0])

            provider_strict = MockProvider([f"```rust\n{warn_src}\n```"])
            strict_trials = run_eval(
                provider=provider_strict,
                models=["mock-model"],
                langs=["rust"],
                problem_ids=["p01_kv_lexer"],
                samples=1,
                max_rounds=0,
                rust_target_dir=Path(tmp),
                deny_rust_warnings=True,
            )
            self.assertEqual(len(strict_trials), 1)
            self.assertFalse(strict_trials[0]["passed"], strict_trials[0])

    def test_cli_smoke_eval_runner_gate_report_and_verify_suite(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_dir = Path(tmp)
            trials_path = tmp_dir / "trials.jsonl"
            md_path = tmp_dir / "report.md"
            json_path = tmp_dir / "report.json"

            buf = io.StringIO()
            with patch("sys.stdout", buf):
                rc_eval = eval_runner.main(
                    [
                        "--provider",
                        "reference",
                        "--problems",
                        "p01_kv_lexer",
                        "--samples",
                        "1",
                        "--out",
                        str(trials_path),
                    ]
                )
            self.assertEqual(rc_eval, 0)
            self.assertTrue(trials_path.is_file())
            lines = [ln for ln in trials_path.read_text(encoding="utf-8").splitlines() if ln.strip()]
            self.assertEqual(len(lines), 2)
            for ln in lines:
                self.assertTrue(json.loads(ln)["passed"])

            buf_report = io.StringIO()
            with patch("sys.stdout", buf_report):
                rc_report = gate_report.main(
                    [
                        "--trials",
                        str(trials_path),
                        "--out-md",
                        str(md_path),
                        "--out-json",
                        str(json_path),
                    ]
                )
            self.assertEqual(rc_report, 0)
            self.assertTrue(md_path.is_file())
            self.assertTrue(json_path.is_file())
            parsed_report = json.loads(json_path.read_text(encoding="utf-8"))
            self.assertEqual(parsed_report["verdict"], "INCOMPLETE")
            self.assertIn("INCOMPLETE", md_path.read_text(encoding="utf-8"))

        ok, errors, summary = verify_suite.verify_suite()
        self.assertTrue(ok, errors)
        self.assertEqual(errors, [])
        self.assertIn("PASSED", summary)


if __name__ == "__main__":
    unittest.main()

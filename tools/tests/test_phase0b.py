import io
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

REPO_ROOT = Path(__file__).resolve().parents[2]
PHASE0B_DIR = REPO_ROOT / "bench" / "phase0b"
MANIFEST_PATH = PHASE0B_DIR / "manifest.json"

from phase0a import eval_runner as phase0a_eval_runner  # noqa: E402
from phase0b import checker, eval_runner, gate_report, verify_suite  # noqa: E402
from phase0b.checker import (  # noqa: E402
    Phase0bCheckOutcome,
    check_faro_phase0b,
    check_rust_phase0b,
    check_zig_phase0b,
    ensure_faro_binary,
)
from phase0b.eval_runner import (  # noqa: E402
    MockProvider,
    Phase0bReferenceProvider,
    build_phase0b_problem_prompt,
    build_system_prompt,
    run_eval,
    run_phase0b_trial,
)
from phase0b.gate_report import compute_phase0b_gate_report, render_markdown  # noqa: E402


def _load_manifest() -> dict:
    return json.loads(MANIFEST_PATH.read_text(encoding="utf-8"))


def _problem_by_id(problem_id: str) -> dict:
    manifest = _load_manifest()
    for prob in manifest["problems"]:
        if prob["id"] == problem_id:
            return prob
    raise KeyError(f"Unknown problem id: {problem_id}")


def _make_trial(
    problem_id: str,
    category: str,
    lang: str,
    passed: bool,
    repair_rounds: int | None,
    *,
    core_contract: bool = False,
    third_party_holdout: bool = False,
    model: str = "test-model",
    sample_idx: int = 0,
    max_rounds: int = 3,
    estimated_tokens: int = 1200,
    contract_kill_rate_pct: float | None = None,
    rounds: list[dict] | None = None,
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
                    "tests_passed": 2 if ok else 0,
                    "tests_failed": 0 if ok else 2,
                    "error_codes": [] if ok else ["E_TEST"],
                    "kill_rate_pct": contract_kill_rate_pct if ok else None,
                }
            )
    return {
        "problem_id": problem_id,
        "category": category,
        "core_contract": core_contract,
        "third_party_holdout": third_party_holdout,
        "lang": lang,
        "model": model,
        "sample_idx": sample_idx,
        "max_rounds": max_rounds,
        "passed": passed,
        "passed_round": repair_rounds if passed else None,
        "repair_rounds": repair_rounds if passed else None,
        "penalized_repair_rounds": penalized,
        "estimated_tokens": estimated_tokens,
        "contract_kill_rate_pct": contract_kill_rate_pct,
        "rounds": rounds,
    }


class TestPhase0bChecker(unittest.TestCase):
    def test_live_faro_check_on_a01_reference_passes_with_kill_rate(self):
        prob = _problem_by_id("a01_binary_search_verified")
        faro_bin = ensure_faro_binary(REPO_ROOT)
        ref_src = (PHASE0B_DIR / prob["faro_reference"]).read_text(encoding="utf-8")

        outcome = check_faro_phase0b(ref_src, prob, REPO_ROOT, faro_bin)
        self.assertIsInstance(outcome, Phase0bCheckOutcome)
        self.assertTrue(outcome.ok, outcome.raw_feedback)
        self.assertGreaterEqual(outcome.tests_passed, 1)
        self.assertEqual(outcome.tests_failed, 0)
        self.assertEqual(outcome.diagnostics, [])
        self.assertIsNotNone(outcome.kill_rate_pct)
        self.assertGreaterEqual(outcome.kill_rate_pct, 80.0)

    def test_live_faro_check_on_broken_candidate_fails_cleanly(self):
        prob = _problem_by_id("a01_binary_search_verified")
        faro_bin = ensure_faro_binary(REPO_ROOT)

        syntax_bad = "pub fn broken( {\n"
        out_syntax = check_faro_phase0b(syntax_bad, prob, REPO_ROOT, faro_bin)
        self.assertFalse(out_syntax.ok)
        self.assertEqual(out_syntax.tests_passed, 0)
        self.assertTrue(any(d.get("code") == "E_SYNTAX" for d in out_syntax.diagnostics))
        self.assertIn("E_SYNTAX", out_syntax.raw_feedback)

        logic_bad = (
            "@verify\n"
            "pub fn binary_search(xs: Slice<i64>, target: i64) -> Option<usize>\n"
            "contract {\n"
            "    require forall(1..xs.len(), |k| xs[k - 1] <= xs[k])\n"
            "    ensure match result {\n"
            "        Some(i) => i < xs.len() && xs[i] == target,\n"
            "        None    => forall(0..xs.len(), |j| xs[j] != target),\n"
            "    }\n"
            "} {\n"
            "    return None\n"
            "}\n"
        )
        out_logic = check_faro_phase0b(logic_bad, prob, REPO_ROOT, faro_bin)
        self.assertFalse(out_logic.ok)
        self.assertGreaterEqual(out_logic.tests_failed, 1)
        self.assertIsNone(out_logic.kill_rate_pct)

    def test_mean_kill_rate_and_zero_tests_passed_guard(self):
        prob = _problem_by_id("a05_bounded_ring_buf")
        payload_multi = {
            "ok": True,
            "elapsed_ms": 12,
            "passed": 2,
            "failed": 0,
            "diagnostics": [],
            "tests": [{"name": "t1", "passed": True}, {"name": "t2", "passed": True}],
            "verification": [
                {"fn_name": "new", "kill_rate_pct": 80},
                {"fn_name": "push", "kill_rate_pct": None},
                {"fn_name": "pop", "kill_rate_pct": 100},
            ],
        }
        proc_ok = subprocess.CompletedProcess(
            args=["faro"], returncode=0, stdout=json.dumps(payload_multi), stderr=""
        )
        with patch.object(checker.subprocess, "run", return_value=proc_ok):
            out = check_faro_phase0b("code", prob, REPO_ROOT, Path("faro"))
        self.assertTrue(out.ok)
        self.assertAlmostEqual(out.kill_rate_pct, 90.0)

        payload_zero_tests = {
            "ok": True,
            "elapsed_ms": 5,
            "passed": 0,
            "failed": 0,
            "diagnostics": [],
            "tests": [],
            "verification": [],
        }
        proc_zero = subprocess.CompletedProcess(
            args=["faro"], returncode=0, stdout=json.dumps(payload_zero_tests), stderr=""
        )
        with patch.object(checker.subprocess, "run", return_value=proc_zero):
            out_zero = check_faro_phase0b("code", prob, REPO_ROOT, Path("faro"))
        self.assertFalse(out_zero.ok)
        self.assertEqual(out_zero.tests_passed, 0)

    def test_rust_and_zig_hooks_handle_missing_toolchain_cleanly(self):
        prob = _problem_by_id("a01_binary_search_verified")
        with patch.object(checker.shutil, "which", return_value=None):
            rust_out = check_rust_phase0b("pub fn binary_search() {}", prob, REPO_ROOT)
            zig_out = check_zig_phase0b("pub fn binarySearch() void {}", prob, REPO_ROOT)

        for out in (rust_out, zig_out):
            self.assertFalse(out.ok)
            self.assertEqual(out.tests_passed, 0)
            self.assertTrue(
                any(d.get("code") == "E_TOOLCHAIN_MISSING" for d in out.diagnostics),
                out.diagnostics,
            )
            self.assertTrue(bool(out.raw_feedback))

    def test_timeout_handling_returns_e_timeout(self):
        prob = _problem_by_id("a01_binary_search_verified")
        with patch.object(
            checker.subprocess,
            "run",
            side_effect=subprocess.TimeoutExpired(cmd=["faro"], timeout=2),
        ) as mock_run:
            faro_out = check_faro_phase0b(
                "code", prob, REPO_ROOT, Path("faro"), timeout_seconds=2
            )
        self.assertFalse(faro_out.ok)
        self.assertEqual(faro_out.diagnostics[0]["code"], "E_TIMEOUT")
        self.assertIn("2s", faro_out.raw_feedback)
        self.assertEqual(mock_run.call_args.kwargs["timeout"], 2)

        with tempfile.TemporaryDirectory() as tmp:
            tmp_dir = Path(tmp)
            rust_test = tmp_dir / "rust_test.rs"
            rust_test.write_text("#[test] fn t() {}\n", encoding="utf-8")
            zig_test = tmp_dir / "zig_test.zig"
            zig_test.write_text("test \"t\" {}\n", encoding="utf-8")

            rust_prob = {"id": "r01", "rust_hidden_test": str(rust_test)}
            zig_prob = {"id": "z01", "zig_hidden_test": str(zig_test)}

            with (
                patch.object(checker.shutil, "which", return_value="/usr/bin/fake"),
                patch.object(
                    checker.subprocess,
                    "run",
                    side_effect=subprocess.TimeoutExpired(cmd=["rustc"], timeout=4),
                ) as mock_rust_run,
            ):
                rust_out = check_rust_phase0b(
                    "pub fn f() {}", rust_prob, REPO_ROOT, timeout_seconds=4
                )
            self.assertFalse(rust_out.ok)
            self.assertEqual(rust_out.diagnostics[0]["code"], "E_TIMEOUT")
            self.assertEqual(mock_rust_run.call_args.kwargs["timeout"], 4)

            with (
                patch.object(checker.shutil, "which", return_value="/usr/bin/fake"),
                patch.object(
                    checker.subprocess,
                    "run",
                    side_effect=subprocess.TimeoutExpired(cmd=["zig"], timeout=5),
                ) as mock_zig_run,
            ):
                zig_out = check_zig_phase0b(
                    "pub fn f() void {}", zig_prob, REPO_ROOT, timeout_seconds=5
                )
            self.assertFalse(zig_out.ok)
            self.assertEqual(zig_out.diagnostics[0]["code"], "E_TIMEOUT")
            self.assertEqual(mock_zig_run.call_args.kwargs["timeout"], 5)

    def test_rust_hook_strips_rustflags_and_emits_e_rust_test_on_failure(self):
        with tempfile.TemporaryDirectory() as tmp:
            rust_test = Path(tmp) / "rust_test.rs"
            rust_test.write_text("#[test] fn t() {}\n", encoding="utf-8")
            rust_prob = {"id": "r01", "rust_hidden_test": str(rust_test)}

            comp_ok = subprocess.CompletedProcess(args=["rustc"], returncode=0, stdout="", stderr="")
            run_fail = subprocess.CompletedProcess(
                args=["runner"],
                returncode=101,
                stdout="test result: FAILED. 0 passed; 1 failed;",
                stderr="",
            )
            with (
                patch.dict(
                    os.environ,
                    {"RUSTFLAGS": "-D warnings", "CARGO_ENCODED_RUSTFLAGS": "-D\x1fwarnings"},
                ),
                patch.object(checker.shutil, "which", return_value="/usr/bin/fake"),
                patch.object(
                    checker.subprocess,
                    "run",
                    side_effect=[comp_ok, run_fail],
                ) as mock_run,
            ):
                out = check_rust_phase0b("pub fn f() {}", rust_prob, REPO_ROOT, timeout_seconds=7)

        self.assertFalse(out.ok)
        self.assertEqual(out.tests_passed, 0)
        self.assertEqual(out.tests_failed, 1)
        self.assertEqual(out.diagnostics[0]["code"], "E_RUST_TEST")
        for call in mock_run.call_args_list:
            self.assertEqual(call.kwargs["timeout"], 7)
            self.assertNotIn("RUSTFLAGS", call.kwargs["env"])
            self.assertNotIn("CARGO_ENCODED_RUSTFLAGS", call.kwargs["env"])


class TestPhase0bEvalRunner(unittest.TestCase):
    def test_reuses_phase0a_provider_helpers_and_reference_provider(self):
        self.assertIs(eval_runner.Provider, phase0a_eval_runner.Provider)
        self.assertIs(eval_runner.MockProvider, phase0a_eval_runner.MockProvider)
        self.assertIs(eval_runner.OpenAICompatProvider, phase0a_eval_runner.OpenAICompatProvider)
        self.assertIs(eval_runner.AnthropicProvider, phase0a_eval_runner.AnthropicProvider)
        self.assertIs(eval_runner.GeminiProvider, phase0a_eval_runner.GeminiProvider)
        self.assertIs(eval_runner.extract_code_block, phase0a_eval_runner.extract_code_block)
        self.assertIs(eval_runner.build_system_prompt, phase0a_eval_runner.build_system_prompt)

        manifest = _load_manifest()
        prob = _problem_by_id("a01_binary_search_verified")
        provider = Phase0bReferenceProvider(phase0b_dir=PHASE0B_DIR, manifest=manifest)
        prompt = build_phase0b_problem_prompt(prob, PHASE0B_DIR, "faro")
        sys_prompt = build_system_prompt(REPO_ROOT, "faro")

        resp = provider.generate(sys_prompt, [{"role": "user", "content": prompt}], "reference")
        expected = (PHASE0B_DIR / prob["faro_reference"]).read_text(encoding="utf-8").strip()
        self.assertEqual(eval_runner.extract_code_block(resp, "faro"), expected)

    def test_phase0b_rust_system_prompt_is_standalone_and_neutral(self):
        rust_sys_prompt = eval_runner._build_system_prompt_for_lang(REPO_ROOT, "rust")
        self.assertIn("Rust 2021", rust_sys_prompt)
        self.assertIn("standard library", rust_sys_prompt)
        self.assertIn("MMIO", rust_sys_prompt)
        self.assertNotIn("Phase 0a", rust_sys_prompt)
        self.assertNotIn("faro_rust_baseline", rust_sys_prompt)
        self.assertIn("```rust", rust_sys_prompt)

    def test_multi_round_repair_loop_with_mock_provider_and_token_estimation(self):
        prob = _problem_by_id("a01_binary_search_verified")
        ref_src = (PHASE0B_DIR / prob["faro_reference"]).read_text(encoding="utf-8").strip()
        bad_src = "pub fn binary_search(xs: Slice<i64>, target: i64) -> Option<usize> {\n    return None\n}\n"

        provider = MockProvider(
            [
                f"```faro\n{bad_src}\n```",
                f"```faro\n{ref_src}\n```",
            ]
        )

        call_count = 0

        def fake_checker(code: str, p: dict) -> Phase0bCheckOutcome:
            nonlocal call_count
            call_count += 1
            if call_count == 1:
                return Phase0bCheckOutcome(
                    ok=False,
                    elapsed_ms=11,
                    tests_passed=0,
                    tests_failed=2,
                    diagnostics=[{"code": "E_RUSTISM_SLICE_BORROW", "severity": "error", "message": "bad"}],
                    verification=[],
                    kill_rate_pct=None,
                    raw_feedback='{"ok":false,"passed":0,"failed":2,"diagnostics":[{"code":"E_RUSTISM_SLICE_BORROW"}]}',
                )
            return Phase0bCheckOutcome(
                ok=True,
                elapsed_ms=42,
                tests_passed=2,
                tests_failed=0,
                diagnostics=[],
                verification=[{"fn_name": "binary_search", "kill_rate_pct": 93}],
                kill_rate_pct=93.0,
                raw_feedback='{"ok":true,"passed":2,"failed":0}',
            )

        sys_prompt = "Faro system prompt"
        prompt_text = build_phase0b_problem_prompt(prob, PHASE0B_DIR, "faro")
        trial = run_phase0b_trial(
            problem=prob,
            lang="faro",
            model="mock-model",
            sample_idx=0,
            provider=provider,
            checker_fn=fake_checker,
            system_prompt=sys_prompt,
            prompt_text=prompt_text,
            max_rounds=3,
        )

        self.assertTrue(trial["passed"])
        self.assertEqual(trial["passed_round"], 1)
        self.assertEqual(trial["repair_rounds"], 1)
        self.assertEqual(trial["penalized_repair_rounds"], 1)
        self.assertEqual(trial["problem_id"], "a01_binary_search_verified")
        self.assertTrue(trial["core_contract"])
        self.assertFalse(trial["third_party_holdout"])
        self.assertEqual(trial["contract_kill_rate_pct"], 93.0)
        self.assertGreater(trial["estimated_tokens"], 0)
        self.assertEqual(len(trial["rounds"]), 2)
        self.assertEqual(trial["rounds"][0]["error_codes"], ["E_RUSTISM_SLICE_BORROW"])
        self.assertEqual(trial["rounds"][0]["tests_failed"], 2)
        self.assertEqual(trial["rounds"][1]["tests_passed"], 2)
        self.assertEqual(len(provider.calls), 2)
        self.assertIn("E_RUSTISM_SLICE_BORROW", provider.calls[1]["messages"][-1]["content"])

    def test_exhausted_rounds_penalized_and_token_count(self):
        prob = _problem_by_id("b01_uart_tx_driver")
        provider = MockProvider(["```faro\nbad1\n```", "```faro\nbad2\n```", "```faro\nbad3\n```"])

        def always_fail(_code: str, _p: dict) -> Phase0bCheckOutcome:
            return Phase0bCheckOutcome(
                ok=False,
                elapsed_ms=5,
                tests_passed=0,
                tests_failed=1,
                diagnostics=[{"code": "E_SYNTAX", "severity": "error", "message": "oops"}],
                verification=[],
                kill_rate_pct=None,
                raw_feedback='{"ok":false}',
            )

        trial = run_phase0b_trial(
            problem=prob,
            lang="faro",
            model="mock-model",
            sample_idx=2,
            provider=provider,
            checker_fn=always_fail,
            system_prompt="sys",
            prompt_text="prompt",
            max_rounds=2,
        )
        self.assertFalse(trial["passed"])
        self.assertIsNone(trial["passed_round"])
        self.assertIsNone(trial["repair_rounds"])
        self.assertEqual(trial["penalized_repair_rounds"], 3)
        self.assertGreater(trial["estimated_tokens"], 0)
        self.assertEqual(len(trial["rounds"]), 3)


class TestPhase0bGateReport(unittest.TestCase):
    def setUp(self):
        self.manifest = _load_manifest()

    def _base_passing_trials(self, faro_rounds: int = 0, rust_rounds: int = 1) -> list[dict]:
        trials: list[dict] = []
        for prob in self.manifest["problems"]:
            is_core = bool(prob.get("core_contract", False))
            is_holdout = bool(prob.get("third_party_holdout", False))
            trials.append(
                _make_trial(
                    prob["id"],
                    prob["category"],
                    "faro",
                    True,
                    faro_rounds,
                    core_contract=is_core,
                    third_party_holdout=is_holdout,
                    contract_kill_rate_pct=92.0 if is_core else None,
                )
            )
            trials.append(
                _make_trial(
                    prob["id"],
                    prob["category"],
                    "rust",
                    True,
                    rust_rounds,
                    core_contract=is_core,
                    third_party_holdout=is_holdout,
                )
            )
        return trials

    def test_pass_case_with_all_four_gates_and_zero_dry_run_case(self):
        trials = self._base_passing_trials(faro_rounds=0, rust_rounds=1)
        report = compute_phase0b_gate_report(trials, self.manifest)
        self.assertEqual(report["verdict"], "PASS", report["reasons"])
        self.assertEqual(report["gates"]["gate_pass_at_3"]["status"], "PASS")
        self.assertEqual(report["gates"]["gate_repair_rounds_vs_rust"]["status"], "PASS")
        self.assertEqual(report["gates"]["gate_repeated_error_codes"]["status"], "PASS")
        self.assertEqual(report["gates"]["gate_core_contract_kill_rate"]["status"], "PASS")
        self.assertGreaterEqual(report["gates"]["gate_core_contract_kill_rate"]["actual"], 80.0)
        self.assertGreater(report["total_estimated_tokens"], 0)

        # Dry-run 0.0 vs 0.0 repair rounds also passes cleanly
        dry_trials = self._base_passing_trials(faro_rounds=0, rust_rounds=0)
        dry_report = compute_phase0b_gate_report(dry_trials, self.manifest)
        self.assertEqual(dry_report["verdict"], "PASS", dry_report["reasons"])
        self.assertEqual(dry_report["gates"]["gate_repair_rounds_vs_rust"]["status"], "PASS")

        md = render_markdown(report)
        self.assertIn("PASS", md)
        self.assertIn("bare_metal", md)
        self.assertIn("algorithms", md)
        self.assertIn("services", md)
        self.assertIn("ui", md)

    def test_fail_on_pass_at_3_below_85_percent(self):
        trials = self._base_passing_trials(faro_rounds=0, rust_rounds=2)
        faro_idxs = [i for i, t in enumerate(trials) if t["lang"] == "faro"][:5]
        for idx in faro_idxs:
            t = trials[idx]
            trials[idx] = _make_trial(
                t["problem_id"],
                t["category"],
                "faro",
                False,
                None,
                core_contract=t["core_contract"],
                third_party_holdout=t["third_party_holdout"],
            )
        # 25/30 = 83.3% < 85%
        report = compute_phase0b_gate_report(trials, self.manifest)
        self.assertEqual(report["verdict"], "FAIL")
        self.assertEqual(report["gates"]["gate_pass_at_3"]["status"], "FAIL")

    def test_fail_on_faro_pass_at_3_below_rust_pass_at_3(self):
        trials = self._base_passing_trials(faro_rounds=0, rust_rounds=2)
        # Fail 2 Faro trials -> 28/30 = 93.3% (>= 85%), while Rust is 30/30 = 100%
        faro_idxs = [i for i, t in enumerate(trials) if t["lang"] == "faro" and not t["core_contract"]][:2]
        for idx in faro_idxs:
            t = trials[idx]
            trials[idx] = _make_trial(
                t["problem_id"],
                t["category"],
                "faro",
                False,
                None,
                core_contract=t["core_contract"],
                third_party_holdout=t["third_party_holdout"],
            )
        report = compute_phase0b_gate_report(trials, self.manifest)
        self.assertEqual(report["verdict"], "FAIL")
        self.assertEqual(report["gates"]["gate_pass_at_3"]["status"], "FAIL")

    def test_fail_on_less_than_30_percent_repair_reduction(self):
        # Faro mean = 0.8, Rust mean = 1.0 -> only 20% reduction (< 30%) -> FAIL
        trials: list[dict] = []
        for idx, prob in enumerate(self.manifest["problems"]):
            is_core = bool(prob.get("core_contract", False))
            faro_r = 1 if idx < 24 else 0  # mean = 24/30 = 0.80
            trials.append(
                _make_trial(
                    prob["id"],
                    prob["category"],
                    "faro",
                    True,
                    faro_r,
                    core_contract=is_core,
                    contract_kill_rate_pct=90.0 if is_core else None,
                )
            )
            trials.append(
                _make_trial(
                    prob["id"],
                    prob["category"],
                    "rust",
                    True,
                    1,
                    core_contract=is_core,
                )
            )

        report = compute_phase0b_gate_report(trials, self.manifest)
        self.assertEqual(report["verdict"], "FAIL")
        self.assertEqual(report["gates"]["gate_repair_rounds_vs_rust"]["status"], "FAIL")

    def test_fail_on_repeated_error_code_in_more_than_3_distinct_problems(self):
        trials = self._base_passing_trials(faro_rounds=0, rust_rounds=2)

        # First: same code in 5 samples across ONLY 3 distinct problems -> should still PASS
        faro_by_pid = {t["problem_id"]: t for t in trials if t["lang"] == "faro"}
        for pid in ("b01_uart_tx_driver", "b02_gpio_pin_ctrl", "b03_timer_compare"):
            faro_by_pid[pid]["rounds"] = [
                {
                    "round": 0,
                    "elapsed_ms": 10,
                    "ok": False,
                    "tests_passed": 0,
                    "tests_failed": 1,
                    "error_codes": ["E_RUSTISM_LIFETIME"],
                    "kill_rate_pct": None,
                },
                {
                    "round": 1,
                    "elapsed_ms": 10,
                    "ok": True,
                    "tests_passed": 2,
                    "tests_failed": 0,
                    "error_codes": [],
                    "kill_rate_pct": None,
                },
            ]
        # Add extra failing sample on b01 with same error code (still only 3 distinct problems!)
        trials.append(
            _make_trial(
                "b01_uart_tx_driver",
                "bare_metal",
                "faro",
                True,
                1,
                sample_idx=1,
                rounds=[
                    {
                        "round": 0,
                        "elapsed_ms": 10,
                        "ok": False,
                        "tests_passed": 0,
                        "tests_failed": 1,
                        "error_codes": ["E_RUSTISM_LIFETIME"],
                        "kill_rate_pct": None,
                    },
                    {
                        "round": 1,
                        "elapsed_ms": 10,
                        "ok": True,
                        "tests_passed": 2,
                        "tests_failed": 0,
                        "error_codes": [],
                        "kill_rate_pct": None,
                    },
                ],
            )
        )
        ok_report = compute_phase0b_gate_report(trials, self.manifest)
        self.assertEqual(ok_report["gates"]["gate_repeated_error_codes"]["status"], "PASS")

        # Now add a 4th distinct problem with E_RUSTISM_LIFETIME -> > 3 distinct problems -> FAIL + spec_revision_required
        faro_by_pid["b04_spi_shift_reg"]["rounds"] = [
            {
                "round": 0,
                "elapsed_ms": 10,
                "ok": False,
                "tests_passed": 0,
                "tests_failed": 1,
                "error_codes": ["E_RUSTISM_LIFETIME"],
                "kill_rate_pct": None,
            },
            {
                "round": 1,
                "elapsed_ms": 10,
                "ok": True,
                "tests_passed": 2,
                "tests_failed": 0,
                "error_codes": [],
                "kill_rate_pct": None,
            },
        ]
        fail_report = compute_phase0b_gate_report(trials, self.manifest)
        self.assertEqual(fail_report["verdict"], "FAIL")
        g3 = fail_report["gates"]["gate_repeated_error_codes"]
        self.assertEqual(g3["status"], "FAIL")
        self.assertTrue(g3["spec_revision_required"])
        self.assertTrue(
            any(
                item["code"] == "E_RUSTISM_LIFETIME"
                and item["problem_count"] == 4
                and item["action"] == "spec_revision_required"
                for item in g3["flagged_error_codes"]
            ),
            g3["flagged_error_codes"],
        )

    def test_fail_on_core_contract_kill_rate_below_80_percent(self):
        trials = self._base_passing_trials(faro_rounds=0, rust_rounds=2)
        for t in trials:
            if t["lang"] == "faro" and t["core_contract"]:
                t["contract_kill_rate_pct"] = 75.0
        report = compute_phase0b_gate_report(trials, self.manifest)
        self.assertEqual(report["verdict"], "FAIL")
        self.assertEqual(report["gates"]["gate_core_contract_kill_rate"]["status"], "FAIL")
        self.assertAlmostEqual(report["gates"]["gate_core_contract_kill_rate"]["actual"], 75.0)

    def test_gate4_omitted_contract_counts_as_zero_and_all_none_is_incomplete(self):
        # 2 core_contract passing trials: one 90.0%, one None (omitted contract) -> mean 45.0% -> FAIL
        trials = [
            _make_trial(
                "a01_binary_search_verified",
                "algorithms",
                "faro",
                True,
                0,
                core_contract=True,
                contract_kill_rate_pct=90.0,
            ),
            _make_trial(
                "a02_merge_intervals",
                "algorithms",
                "faro",
                True,
                0,
                core_contract=True,
                contract_kill_rate_pct=None,
            ),
            _make_trial(
                "a01_binary_search_verified",
                "algorithms",
                "rust",
                True,
                1,
                core_contract=True,
            ),
            _make_trial(
                "a02_merge_intervals",
                "algorithms",
                "rust",
                True,
                1,
                core_contract=True,
            ),
        ]
        report = compute_phase0b_gate_report(trials, self.manifest)
        g4 = report["gates"]["gate_core_contract_kill_rate"]
        self.assertEqual(report["verdict"], "FAIL")
        self.assertEqual(g4["status"], "FAIL")
        self.assertAlmostEqual(g4["actual"], 45.0)
        self.assertEqual(g4["core_passed"], 2)
        self.assertEqual(g4["measured_trials"], 1)

        # If ALL passing core trials have None kill rate (--verify not run), Gate 4 is INCOMPLETE
        all_none_trials = [
            _make_trial(
                "a01_binary_search_verified",
                "algorithms",
                "faro",
                True,
                0,
                core_contract=True,
                contract_kill_rate_pct=None,
            ),
            _make_trial(
                "a02_merge_intervals",
                "algorithms",
                "faro",
                True,
                0,
                core_contract=True,
                contract_kill_rate_pct=None,
            ),
            _make_trial(
                "a01_binary_search_verified",
                "algorithms",
                "rust",
                True,
                1,
                core_contract=True,
            ),
            _make_trial(
                "a02_merge_intervals",
                "algorithms",
                "rust",
                True,
                1,
                core_contract=True,
            ),
        ]
        inc_report = compute_phase0b_gate_report(all_none_trials, self.manifest)
        inc_g4 = inc_report["gates"]["gate_core_contract_kill_rate"]
        self.assertEqual(inc_report["verdict"], "INCOMPLETE")
        self.assertEqual(inc_g4["status"], "INCOMPLETE")
        self.assertIsNone(inc_g4["actual"])
        self.assertEqual(inc_g4["measured_trials"], 0)

    def test_zig_trials_included_in_holdout_and_model_breakdowns(self):
        trials = self._base_passing_trials(faro_rounds=0, rust_rounds=1)
        for prob in self.manifest["problems"][:2]:
            trials.append(
                _make_trial(
                    prob["id"],
                    prob["category"],
                    "zig",
                    True,
                    0,
                    core_contract=bool(prob.get("core_contract", False)),
                    third_party_holdout=bool(prob.get("third_party_holdout", False)),
                    model="zig-model",
                )
            )
        report = compute_phase0b_gate_report(trials, self.manifest)
        self.assertIn("zig", report["by_lang"])
        self.assertIn("zig", report["by_holdout"]["holdout"])
        self.assertIn("zig", report["by_holdout"]["non_holdout"])
        self.assertIn("zig", report["by_model"]["zig-model"])
        self.assertIn("zig", report["by_model"]["test-model"])
        self.assertEqual(report["by_model"]["zig-model"]["zig"]["total_trials"], 2)

    def test_incomplete_without_rust_baseline(self):
        trials = [t for t in self._base_passing_trials(faro_rounds=0, rust_rounds=1) if t["lang"] == "faro"]
        report = compute_phase0b_gate_report(trials, self.manifest)
        self.assertEqual(report["verdict"], "INCOMPLETE")
        self.assertEqual(report["gates"]["gate_pass_at_3"]["status"], "INCOMPLETE")
        self.assertEqual(report["gates"]["gate_repair_rounds_vs_rust"]["status"], "INCOMPLETE")


class TestPhase0bCliAndVerifySuite(unittest.TestCase):
    def test_cli_smoke_eval_runner_and_gate_report(self):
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
                        "a01_binary_search_verified",
                        "--lang",
                        "faro",
                        "--samples",
                        "1",
                        "--out",
                        str(trials_path),
                    ]
                )
            self.assertEqual(rc_eval, 0)
            self.assertTrue(trials_path.is_file())
            lines = [ln for ln in trials_path.read_text(encoding="utf-8").splitlines() if ln.strip()]
            self.assertEqual(len(lines), 1)
            row = json.loads(lines[0])
            self.assertTrue(row["passed"])
            self.assertGreaterEqual(row["contract_kill_rate_pct"], 80.0)

            buf_rep = io.StringIO()
            with patch("sys.stdout", buf_rep):
                rc_rep = gate_report.main(
                    [
                        "--trials",
                        str(trials_path),
                        "--out-md",
                        str(md_path),
                        "--out-json",
                        str(json_path),
                    ]
                )
            self.assertEqual(rc_rep, 0)
            self.assertTrue(md_path.is_file())
            self.assertTrue(json_path.is_file())
            parsed = json.loads(json_path.read_text(encoding="utf-8"))
            self.assertEqual(parsed["verdict"], "INCOMPLETE")
            self.assertIn("INCOMPLETE", md_path.read_text(encoding="utf-8"))

    def test_verify_suite_passes_end_to_end(self):
        ok, errors, summary = verify_suite.verify_suite()
        self.assertTrue(ok, errors)
        self.assertEqual(errors, [])
        self.assertIn("PASS", summary)


if __name__ == "__main__":
    unittest.main()

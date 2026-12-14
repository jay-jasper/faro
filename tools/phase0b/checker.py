"""Compiler + hidden-test + contract-verification wrappers for Phase 0b solutions."""

from __future__ import annotations

from dataclasses import dataclass
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time

if __package__ and __package__.startswith("tools."):
    from tools.phase0a.checker import ensure_faro_binary
else:
    _tools_dir = str(Path(__file__).resolve().parents[1])
    if _tools_dir not in sys.path:
        sys.path.insert(0, _tools_dir)
    from phase0a.checker import ensure_faro_binary


@dataclass
class Phase0bCheckOutcome:
    ok: bool
    elapsed_ms: int
    tests_passed: int
    tests_failed: int
    diagnostics: list[dict]
    verification: list[dict]
    kill_rate_pct: float | None
    raw_feedback: str


def _resolve_phase0b_path(repo_root: Path, rel_or_abs: str | Path) -> Path:
    path = Path(rel_or_abs)
    if path.is_absolute():
        return path
    return repo_root / "bench" / "phase0b" / path


def _mean_kill_rate(verification: list[dict]) -> float | None:
    rates: list[float] = []
    for entry in verification:
        if not isinstance(entry, dict):
            continue
        rate = entry.get("kill_rate_pct")
        if rate is not None:
            rates.append(float(rate))
    if not rates:
        return None
    return sum(rates) / len(rates)


def check_faro_phase0b(
    candidate_source: str,
    problem: dict,
    repo_root: Path,
    faro_bin: Path,
    verify_contracts: bool | None = None,
    timeout_seconds: int = 30,
) -> Phase0bCheckOutcome:
    """Run `faro test --json [--verify]` on candidate `solution.faro` and its hidden test."""
    hidden_test_rel = problem.get("faro_hidden_test")
    if not hidden_test_rel:
        msg = f"Problem {problem.get('id', '<unknown>')} missing 'faro_hidden_test'"
        return Phase0bCheckOutcome(
            ok=False,
            elapsed_ms=0,
            tests_passed=0,
            tests_failed=0,
            diagnostics=[{"code": "E_MISSING_TEST", "severity": "error", "message": msg}],
            verification=[],
            kill_rate_pct=None,
            raw_feedback=msg,
        )

    hidden_test_path = _resolve_phase0b_path(repo_root, hidden_test_rel)
    if not hidden_test_path.is_file():
        msg = f"Missing hidden test file: {hidden_test_path}"
        return Phase0bCheckOutcome(
            ok=False,
            elapsed_ms=0,
            tests_passed=0,
            tests_failed=0,
            diagnostics=[{"code": "E_MISSING_TEST", "severity": "error", "message": msg}],
            verification=[],
            kill_rate_pct=None,
            raw_feedback=msg,
        )

    should_verify = (
        bool(problem.get("core_contract", False))
        if verify_contracts is None
        else bool(verify_contracts)
    )

    with tempfile.TemporaryDirectory() as tmp:
        tmp_file = Path(tmp) / "solution.faro"
        tmp_file.write_text(candidate_source, encoding="utf-8")

        cmd = [str(faro_bin), "test", "--json"]
        if should_verify:
            cmd.append("--verify")
        cmd.extend([str(tmp_file), str(hidden_test_path)])

        t0 = time.monotonic()
        try:
            proc = subprocess.run(
                cmd,
                capture_output=True,
                text=True,
                timeout=timeout_seconds,
            )
        except subprocess.TimeoutExpired:
            wall_ms = int((time.monotonic() - t0) * 1000)
            return _timeout_outcome("faro test", timeout_seconds, wall_ms)
        wall_ms = int((time.monotonic() - t0) * 1000)

    stdout = proc.stdout.strip()
    stderr = proc.stderr.strip()

    payload_ok = False
    elapsed_ms = wall_ms
    tests_passed = 0
    tests_failed = 0
    diagnostics: list[dict] = []
    verification: list[dict] = []

    if stdout:
        try:
            payload = json.loads(stdout)
            if not isinstance(payload, dict):
                raise ValueError(f"Expected JSON object, got {type(payload).__name__}")
            payload_ok = payload.get("ok") is True
            elapsed_ms = int(payload.get("elapsed_ms", wall_ms))
            tests_passed = int(payload.get("passed", 0))
            tests_failed = int(payload.get("failed", 0))
            raw_diags = payload.get("diagnostics", [])
            if isinstance(raw_diags, list):
                diagnostics = [d for d in raw_diags if isinstance(d, dict)]
            # Parse tests list cleanly for schema validation / fallback counts if needed.
            raw_tests = payload.get("tests", [])
            if isinstance(raw_tests, list) and tests_passed == 0 and tests_failed == 0 and raw_tests:
                tests_passed = sum(
                    1 for t in raw_tests if isinstance(t, dict) and t.get("passed") is True
                )
                tests_failed = sum(
                    1 for t in raw_tests if isinstance(t, dict) and t.get("passed") is False
                )
            raw_verif = payload.get("verification", [])
            if isinstance(raw_verif, list):
                verification = [v for v in raw_verif if isinstance(v, dict)]
        except (json.JSONDecodeError, ValueError, TypeError) as exc:
            payload_ok = False
            diagnostics = [
                {
                    "code": "E_INTERNAL_JSON",
                    "severity": "error",
                    "message": f"Invalid JSON from faro test ({exc}): {stdout}",
                }
            ]
    else:
        diagnostics = [
            {
                "code": "E_PROCESS_FAIL",
                "severity": "error",
                "message": stderr or f"faro test exited with status {proc.returncode}",
            }
        ]

    kill_rate_pct = _mean_kill_rate(verification)
    ok = (
        payload_ok is True
        and proc.returncode == 0
        and tests_passed >= 1
        and tests_failed == 0
    )

    if ok:
        raw_feedback = stdout
    else:
        raw_feedback = (
            stdout
            or stderr
            or f"faro test failed (rc={proc.returncode}, passed={tests_passed}, failed={tests_failed})"
        )
        if payload_ok and tests_passed == 0:
            raw_feedback = (
                f"{raw_feedback}\nNo tests were executed (tests_passed=0, tests_failed={tests_failed})."
            ).strip()

    return Phase0bCheckOutcome(
        ok=ok,
        elapsed_ms=elapsed_ms,
        tests_passed=tests_passed,
        tests_failed=tests_failed,
        diagnostics=diagnostics,
        verification=verification,
        kill_rate_pct=kill_rate_pct,
        raw_feedback=raw_feedback,
    )


def _timeout_outcome(label: str, timeout_seconds: int, elapsed_ms: int) -> Phase0bCheckOutcome:
    msg = f"{label} timed out after {timeout_seconds}s."
    return Phase0bCheckOutcome(
        ok=False,
        elapsed_ms=elapsed_ms,
        tests_passed=0,
        tests_failed=0,
        diagnostics=[{"code": "E_TIMEOUT", "severity": "error", "message": msg}],
        verification=[],
        kill_rate_pct=None,
        raw_feedback=msg,
    )


def _toolchain_missing_outcome(tool_label: str) -> Phase0bCheckOutcome:
    msg = f"{tool_label} toolchain not found on PATH."
    return Phase0bCheckOutcome(
        ok=False,
        elapsed_ms=0,
        tests_passed=0,
        tests_failed=0,
        diagnostics=[{"code": "E_TOOLCHAIN_MISSING", "severity": "error", "message": msg}],
        verification=[],
        kill_rate_pct=None,
        raw_feedback=msg,
    )


def _missing_baseline_test_outcome(lang: str, problem: dict) -> Phase0bCheckOutcome:
    msg = f"No {lang} hidden test configured for problem {problem.get('id', '<unknown>')}."
    return Phase0bCheckOutcome(
        ok=False,
        elapsed_ms=0,
        tests_passed=0,
        tests_failed=0,
        diagnostics=[{"code": "E_NO_BASELINE_TEST", "severity": "error", "message": msg}],
        verification=[],
        kill_rate_pct=None,
        raw_feedback=msg,
    )


def check_rust_phase0b(
    candidate_source: str,
    problem: dict,
    repo_root: Path,
    timeout_seconds: int = 30,
) -> Phase0bCheckOutcome:
    """Baseline hook for Rust Phase 0b evaluation using `cargo`/`rustc` if available."""
    cargo_bin = shutil.which("cargo")
    rustc_bin = shutil.which("rustc")
    if cargo_bin is None or rustc_bin is None:
        return _toolchain_missing_outcome("Rust ('cargo'/'rustc')")

    rust_test_rel = problem.get("rust_hidden_test")
    if not rust_test_rel:
        return _missing_baseline_test_outcome("Rust", problem)

    rust_test_path = _resolve_phase0b_path(repo_root, rust_test_rel)
    if not rust_test_path.is_file():
        return _missing_baseline_test_outcome("Rust", problem)

    env = os.environ.copy()
    env.pop("RUSTFLAGS", None)
    env.pop("CARGO_ENCODED_RUSTFLAGS", None)

    with tempfile.TemporaryDirectory() as tmp:
        tmp_dir = Path(tmp)
        sol_path = tmp_dir / "solution.rs"
        sol_path.write_text(candidate_source, encoding="utf-8")
        harness_path = tmp_dir / "test_harness.rs"
        test_src = rust_test_path.read_text(encoding="utf-8")
        harness_path.write_text(
            f"pub mod solution;\n{test_src}\n",
            encoding="utf-8",
        )
        exe_path = tmp_dir / "rust_test_runner"

        t0 = time.monotonic()
        try:
            comp = subprocess.run(
                [
                    rustc_bin,
                    "--edition",
                    "2021",
                    "--test",
                    "--error-format=json",
                    str(harness_path),
                    "-o",
                    str(exe_path),
                ],
                cwd=tmp_dir,
                env=env,
                capture_output=True,
                text=True,
                timeout=timeout_seconds,
            )
        except subprocess.TimeoutExpired:
            elapsed_ms = int((time.monotonic() - t0) * 1000)
            return _timeout_outcome("rustc --test", timeout_seconds, elapsed_ms)

        if comp.returncode != 0:
            elapsed_ms = int((time.monotonic() - t0) * 1000)
            diagnostics: list[dict] = []
            rendered: list[str] = []
            for line in comp.stderr.splitlines():
                line = line.strip()
                if not line:
                    continue
                try:
                    msg = json.loads(line)
                except json.JSONDecodeError:
                    continue
                if isinstance(msg, dict) and msg.get("level") == "error":
                    code_obj = msg.get("code")
                    code = code_obj.get("code") if isinstance(code_obj, dict) else None
                    diagnostics.append(
                        {
                            "code": code or "E_RUSTC",
                            "severity": "error",
                            "message": msg.get("message", ""),
                        }
                    )
                    if msg.get("rendered"):
                        rendered.append(str(msg["rendered"]).rstrip())
            if not diagnostics:
                diagnostics.append(
                    {
                        "code": "E_RUSTC",
                        "severity": "error",
                        "message": comp.stderr.strip() or "rustc compilation failed",
                    }
                )
            return Phase0bCheckOutcome(
                ok=False,
                elapsed_ms=elapsed_ms,
                tests_passed=0,
                tests_failed=0,
                diagnostics=diagnostics,
                verification=[],
                kill_rate_pct=None,
                raw_feedback="\n".join(rendered) or comp.stderr.strip(),
            )

        try:
            run = subprocess.run(
                [str(exe_path)],
                cwd=tmp_dir,
                env=env,
                capture_output=True,
                text=True,
                timeout=timeout_seconds,
            )
        except subprocess.TimeoutExpired:
            elapsed_ms = int((time.monotonic() - t0) * 1000)
            return _timeout_outcome("rust test", timeout_seconds, elapsed_ms)
        elapsed_ms = int((time.monotonic() - t0) * 1000)

    combined = f"{run.stdout}\n{run.stderr}".strip()
    m = re.search(r"(\d+)\s+passed;\s+(\d+)\s+failed", combined)
    tests_passed = int(m.group(1)) if m else (1 if run.returncode == 0 else 0)
    tests_failed = int(m.group(2)) if m else (0 if run.returncode == 0 else 1)
    ok = run.returncode == 0 and tests_passed >= 1 and tests_failed == 0
    diagnostics = (
        []
        if ok
        else [
            {
                "code": "E_RUST_TEST",
                "severity": "error",
                "message": combined or f"rust test failed with status {run.returncode}",
            }
        ]
    )
    return Phase0bCheckOutcome(
        ok=ok,
        elapsed_ms=elapsed_ms,
        tests_passed=tests_passed,
        tests_failed=tests_failed,
        diagnostics=diagnostics,
        verification=[],
        kill_rate_pct=None,
        raw_feedback=combined,
    )


def check_zig_phase0b(
    candidate_source: str,
    problem: dict,
    repo_root: Path,
    timeout_seconds: int = 30,
) -> Phase0bCheckOutcome:
    """Baseline hook for Zig Phase 0b evaluation using `zig test` if available."""
    zig_bin = shutil.which("zig")
    if zig_bin is None:
        return _toolchain_missing_outcome("Zig ('zig')")

    zig_test_rel = problem.get("zig_hidden_test")
    if not zig_test_rel:
        return _missing_baseline_test_outcome("Zig", problem)

    zig_test_path = _resolve_phase0b_path(repo_root, zig_test_rel)
    if not zig_test_path.is_file():
        return _missing_baseline_test_outcome("Zig", problem)

    with tempfile.TemporaryDirectory() as tmp:
        tmp_dir = Path(tmp)
        (tmp_dir / "solution.zig").write_text(candidate_source, encoding="utf-8")
        test_file = tmp_dir / "test_runner.zig"
        test_file.write_text(zig_test_path.read_text(encoding="utf-8"), encoding="utf-8")

        t0 = time.monotonic()
        try:
            proc = subprocess.run(
                [zig_bin, "test", str(test_file)],
                cwd=tmp_dir,
                capture_output=True,
                text=True,
                timeout=timeout_seconds,
            )
        except subprocess.TimeoutExpired:
            elapsed_ms = int((time.monotonic() - t0) * 1000)
            return _timeout_outcome("zig test", timeout_seconds, elapsed_ms)
        elapsed_ms = int((time.monotonic() - t0) * 1000)

    combined = f"{proc.stdout}\n{proc.stderr}".strip()
    m = re.search(r"(\d+)\s+of\s+(\d+)\s+tests?\s+passed", combined)
    if m:
        tests_passed = int(m.group(1))
        total_tests = int(m.group(2))
        tests_failed = max(0, total_tests - tests_passed)
    else:
        tests_passed = 1 if proc.returncode == 0 else 0
        tests_failed = 0 if proc.returncode == 0 else 1

    ok = proc.returncode == 0 and tests_passed >= 1 and tests_failed == 0
    diagnostics = (
        []
        if ok
        else [
            {
                "code": "E_ZIG_TEST",
                "severity": "error",
                "message": combined or f"zig test failed with status {proc.returncode}",
            }
        ]
    )
    return Phase0bCheckOutcome(
        ok=ok,
        elapsed_ms=elapsed_ms,
        tests_passed=tests_passed,
        tests_failed=tests_failed,
        diagnostics=diagnostics,
        verification=[],
        kill_rate_pct=None,
        raw_feedback=combined,
    )

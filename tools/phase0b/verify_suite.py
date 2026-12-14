#!/usr/bin/env python3
"""Offline verification checklist for the complete Phase 0b benchmark suite."""

from __future__ import annotations

import argparse
from collections import Counter
import json
from pathlib import Path
import sys

if __package__ and __package__.startswith("tools."):
    from tools.phase0b.checker import check_faro_phase0b, ensure_faro_binary
    from tools.phase0b.eval_runner import run_eval
    from tools.phase0b.gate_report import compute_phase0b_gate_report, render_markdown
else:
    _tools_dir = str(Path(__file__).resolve().parents[1])
    if _tools_dir not in sys.path:
        sys.path.insert(0, _tools_dir)
    from phase0b.checker import check_faro_phase0b, ensure_faro_binary
    from phase0b.eval_runner import run_eval
    from phase0b.gate_report import compute_phase0b_gate_report, render_markdown

REPO_ROOT = Path(__file__).resolve().parents[2]
DEFAULT_PHASE0B_DIR = REPO_ROOT / "bench" / "phase0b"
DEFAULT_MANIFEST_PATH = DEFAULT_PHASE0B_DIR / "manifest.json"

EXPECTED_CATEGORY_COUNTS = {
    "bare_metal": 7,
    "algorithms": 8,
    "services": 8,
    "ui": 7,
}


def verify_manifest(manifest_path: Path, phase0b_dir: Path) -> tuple[dict, list[str]]:
    errors: list[str] = []
    if not manifest_path.is_file():
        return {}, [f"Missing manifest file: {manifest_path}"]

    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    for key in ("version", "gate", "problems"):
        if key not in manifest:
            errors.append(f"Manifest missing top-level key: {key}")

    problems = manifest.get("problems")
    if not isinstance(problems, list):
        errors.append("Manifest 'problems' must be a list")
        return manifest, errors

    if len(problems) < 30:
        errors.append(f"Expected >= 30 problems in manifest, found {len(problems)}")

    counts = Counter(p.get("category") for p in problems if isinstance(p, dict))
    for cat, expected_n in EXPECTED_CATEGORY_COUNTS.items():
        if counts.get(cat, 0) != expected_n:
            errors.append(
                f"Expected {expected_n} problems in category '{cat}', found {counts.get(cat, 0)}"
            )

    min_holdout_ratio = float(
        manifest.get("gate", {}).get("min_third_party_holdout_ratio", 0.30)
    )
    holdout_count = sum(
        1 for p in problems if isinstance(p, dict) and bool(p.get("third_party_holdout", False))
    )
    holdout_ratio = holdout_count / len(problems) if problems else 0.0
    if holdout_ratio < min_holdout_ratio - 1e-9:
        errors.append(
            f"third_party_holdout ratio {holdout_ratio:.1%} ({holdout_count}/{len(problems)}) "
            f"is below {min_holdout_ratio:.1%}"
        )

    required_prob_keys = (
        "id",
        "category",
        "title",
        "third_party_holdout",
        "core_contract",
        "prompt_file",
        "faro_reference",
        "faro_hidden_test",
        "required_symbols",
    )
    for idx, prob in enumerate(problems):
        if not isinstance(prob, dict):
            errors.append(f"Problem #{idx} is not an object")
            continue
        for key in required_prob_keys:
            if key not in prob:
                errors.append(f"Problem {prob.get('id', idx)} missing key '{key}'")
        for file_key in ("prompt_file", "faro_reference", "faro_hidden_test"):
            rel = prob.get(file_key)
            if isinstance(rel, str):
                target = phase0b_dir / rel
                if not target.is_file():
                    errors.append(
                        f"Problem {prob.get('id', idx)} missing {file_key}: {target}"
                    )

    return manifest, errors


def verify_references(
    manifest: dict,
    phase0b_dir: Path,
    repo_root: Path,
) -> tuple[float | None, list[str]]:
    errors: list[str] = []
    faro_bin = ensure_faro_binary(repo_root)
    min_kill_pct = float(
        manifest.get("gate", {}).get("min_core_contract_kill_rate", 0.80)
    ) * 100.0
    core_rates: list[float] = []

    for prob in manifest.get("problems", []):
        pid = prob["id"]
        faro_src = (phase0b_dir / prob["faro_reference"]).read_text(encoding="utf-8")
        outcome = check_faro_phase0b(faro_src, prob, repo_root, faro_bin)
        if not outcome.ok or outcome.diagnostics:
            errors.append(
                f"Faro reference {pid} failed check: {outcome.raw_feedback or outcome.diagnostics}"
            )
        if prob.get("core_contract"):
            if outcome.kill_rate_pct is None:
                errors.append(f"Core contract reference {pid} returned null kill_rate_pct")
            else:
                core_rates.append(outcome.kill_rate_pct)
                if outcome.kill_rate_pct < min_kill_pct:
                    errors.append(
                        f"Core contract reference {pid} kill_rate_pct={outcome.kill_rate_pct:.1f}% < {min_kill_pct:.1f}%"
                    )

    mean_core_kill = sum(core_rates) / len(core_rates) if core_rates else None
    return mean_core_kill, errors


def _synthetic_zero_round_rust_trials(manifest: dict) -> list[dict]:
    rust_trials: list[dict] = []
    for prob in manifest.get("problems", []):
        rust_trials.append(
            {
                "problem_id": prob["id"],
                "category": prob["category"],
                "core_contract": bool(prob.get("core_contract", False)),
                "third_party_holdout": bool(prob.get("third_party_holdout", False)),
                "lang": "rust",
                "model": "synthetic-rust-zero-round",
                "sample_idx": 0,
                "max_rounds": 3,
                "passed": True,
                "passed_round": 0,
                "repair_rounds": 0,
                "penalized_repair_rounds": 0,
                "estimated_tokens": 0,
                "contract_kill_rate_pct": None,
                "rounds": [
                    {
                        "round": 0,
                        "elapsed_ms": 0,
                        "ok": True,
                        "tests_passed": 1,
                        "tests_failed": 0,
                        "error_codes": [],
                        "kill_rate_pct": None,
                    }
                ],
            }
        )
    return rust_trials


def verify_dry_run(
    manifest: dict,
    manifest_path: Path,
    repo_root: Path,
) -> tuple[dict, list[str]]:
    errors: list[str] = []
    faro_trials = run_eval(
        provider_name="reference",
        models=["reference"],
        langs=["faro"],
        samples=1,
        max_rounds=3,
        repo_root=repo_root,
        manifest_path=manifest_path,
        out_path=None,
    )
    trials = faro_trials + _synthetic_zero_round_rust_trials(manifest)
    report = compute_phase0b_gate_report(trials, manifest)
    md = render_markdown(report)

    if report["verdict"] != "PASS":
        errors.append(
            f"Dry-run verdict expected PASS, got {report['verdict']}: {report['reasons']}"
        )
    faro_summary = report["by_lang"]["faro"]
    if faro_summary["pass_at_1"] != 1.0:
        errors.append(f"Dry-run faro pass_at_1={faro_summary['pass_at_1']} (expected 1.0)")
    if faro_summary["pass_at_3"] != 1.0:
        errors.append(f"Dry-run faro pass_at_3={faro_summary['pass_at_3']} (expected 1.0)")
    g4_actual = report["gates"]["gate_core_contract_kill_rate"]["actual"]
    if g4_actual is None or g4_actual < 80.0:
        errors.append(
            f"Dry-run core_contract_kill_rate={g4_actual} (expected >= 80.0)"
        )
    if "PASS" not in md:
        errors.append("Dry-run rendered markdown does not contain 'PASS'")

    return report, errors


def verify_suite(
    repo_root: Path = REPO_ROOT,
    manifest_path: Path = DEFAULT_MANIFEST_PATH,
) -> tuple[bool, list[str], str]:
    """Run all Phase 0b verification checks; returns (ok, errors, summary)."""
    phase0b_dir = manifest_path.parent
    all_errors: list[str] = []

    manifest, manifest_errs = verify_manifest(manifest_path, phase0b_dir)
    all_errors.extend(manifest_errs)

    mean_core_kill: float | None = None
    report: dict | None = None
    if not manifest_errs:
        mean_core_kill, ref_errs = verify_references(manifest, phase0b_dir, repo_root)
        all_errors.extend(ref_errs)

        if not ref_errs:
            report, dry_errs = verify_dry_run(manifest, manifest_path, repo_root)
            all_errors.extend(dry_errs)

    if all_errors:
        return False, all_errors, "Phase 0b suite verification FAILED."

    assert report is not None
    problems = manifest["problems"]
    cat_counts = Counter(p.get("category") for p in problems if isinstance(p, dict))
    cat_order = list(EXPECTED_CATEGORY_COUNTS) + [
        c for c in sorted(cat_counts) if c is not None and c not in EXPECTED_CATEGORY_COUNTS
    ]
    cat_summary = ", ".join(f"{cat_counts.get(cat, 0)} {cat}" for cat in cat_order)
    holdout_count = sum(1 for p in problems if p.get("third_party_holdout"))
    kill_str = f"{mean_core_kill:.1f}%" if mean_core_kill is not None else "n/a"
    faro_stats = report["by_lang"]["faro"]
    mean_rr = faro_stats["mean_repair_rounds_passed"]
    rr_str = f"{mean_rr:.2f}" if mean_rr is not None else "n/a"
    summary = (
        "Phase 0b suite verification PASSED: "
        f"{len(problems)} problems ({cat_summary}), "
        f"holdout={holdout_count}/{len(problems)} ({holdout_count / len(problems):.1%}), "
        f"{len(problems)} Faro refs ok (core_contract mean kill_rate={kill_str}), "
        f"dry-run verdict={report['verdict']} "
        f"(pass@1={faro_stats['pass_at_1']:.1%}, pass@3={faro_stats['pass_at_3']:.1%}, repair_rounds={rr_str})."
    )
    return True, [], summary


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="Verify Phase 0b benchmark suite end-to-end.")
    ap.add_argument("--manifest", type=Path, default=DEFAULT_MANIFEST_PATH)
    args = ap.parse_args(argv)

    ok, errors, summary = verify_suite(REPO_ROOT, args.manifest)
    if not ok:
        print(summary, file=sys.stderr)
        for err in errors:
            print(f"FAIL: {err}", file=sys.stderr)
        return 1
    print(summary)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

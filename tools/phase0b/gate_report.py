"""Phase 0b §12.2 gate evaluation math and Markdown/JSON report generator."""

from __future__ import annotations

import argparse
from collections import Counter, defaultdict
import json
from pathlib import Path
import sys
from typing import Any

if __package__ in (None, ""):
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

REPO_ROOT = Path(__file__).resolve().parents[2]
DEFAULT_MANIFEST_PATH = REPO_ROOT / "bench" / "phase0b" / "manifest.json"
STANDARD_CATEGORIES = ("bare_metal", "algorithms", "services", "ui")


def _trial_repair_rounds(trial: dict) -> int | None:
    if not trial.get("passed"):
        return None
    rr = trial.get("repair_rounds")
    if rr is None:
        rr = trial.get("passed_round")
    return int(rr) if rr is not None else None


def _trial_penalized_rounds(trial: dict, default_max_rounds: int) -> int:
    if "penalized_repair_rounds" in trial and trial["penalized_repair_rounds"] is not None:
        return int(trial["penalized_repair_rounds"])
    rr = _trial_repair_rounds(trial)
    if rr is not None:
        return rr
    max_r = int(trial.get("max_rounds", default_max_rounds))
    return max_r + 1


def _summarize_trials(trials: list[dict], max_rounds: int) -> dict[str, Any]:
    total = len(trials)
    if total == 0:
        return {
            "total_trials": 0,
            "passed_trials": 0,
            "pass_at_1": 0.0,
            "pass_at_3": 0.0,
            "mean_repair_rounds_passed": None,
            "mean_repair_rounds_penalized": None,
            "estimated_tokens": 0,
        }

    pass_1_count = 0
    pass_3_count = 0
    passed_rounds: list[int] = []
    penalized_rounds: list[int] = []
    total_tokens = 0
    pass_3_limit = min(3, max_rounds) if max_rounds > 0 else 0

    for trial in trials:
        rr = _trial_repair_rounds(trial)
        penalized_rounds.append(_trial_penalized_rounds(trial, max_rounds))
        total_tokens += int(trial.get("estimated_tokens") or 0)
        if trial.get("passed") and rr is not None:
            passed_rounds.append(rr)
            if rr == 0:
                pass_1_count += 1
            if rr <= pass_3_limit:
                pass_3_count += 1

    mean_passed = sum(passed_rounds) / len(passed_rounds) if passed_rounds else None
    mean_penalized = sum(penalized_rounds) / total

    return {
        "total_trials": total,
        "passed_trials": len(passed_rounds),
        "pass_at_1": pass_1_count / total,
        "pass_at_3": pass_3_count / total,
        "mean_repair_rounds_passed": mean_passed,
        "mean_repair_rounds_penalized": mean_penalized,
        "estimated_tokens": total_tokens,
    }


def _compute_lang_breakdown(
    trials: list[dict],
    categories: list[str],
    models: list[str],
    holdout_ids: set[str],
    max_rounds: int,
) -> dict[str, Any]:
    summary = _summarize_trials(trials, max_rounds)
    summary["by_category"] = {
        cat: _summarize_trials([t for t in trials if t.get("category") == cat], max_rounds)
        for cat in categories
    }
    summary["by_holdout"] = {
        "holdout": _summarize_trials(
            [t for t in trials if _is_holdout(t, holdout_ids)], max_rounds
        ),
        "non_holdout": _summarize_trials(
            [t for t in trials if not _is_holdout(t, holdout_ids)], max_rounds
        ),
    }
    summary["by_model"] = {
        model: _summarize_trials([t for t in trials if t.get("model") == model], max_rounds)
        for model in models
    }
    return summary


def _is_holdout(trial: dict, holdout_ids: set[str]) -> bool:
    if "third_party_holdout" in trial:
        return bool(trial["third_party_holdout"])
    return trial.get("problem_id") in holdout_ids


def _is_core_contract(trial: dict, core_contract_ids: set[str]) -> bool:
    if "core_contract" in trial:
        return bool(trial["core_contract"])
    return trial.get("problem_id") in core_contract_ids


def _trial_kill_rate(trial: dict) -> float | None:
    rate = trial.get("contract_kill_rate_pct")
    if rate is not None:
        return float(rate)
    for rnd in reversed(trial.get("rounds", []) or []):
        if isinstance(rnd, dict) and rnd.get("ok") and rnd.get("kill_rate_pct") is not None:
            return float(rnd["kill_rate_pct"])
    return None


def compute_phase0b_gate_report(trials: list[dict], manifest: dict) -> dict[str, Any]:
    """Compute Phase 0b metrics, breakdowns, and all 4 §12.2 gate verdicts."""
    gate_cfg = manifest.get("gate", {})
    max_rounds = int(gate_cfg.get("max_repair_rounds", 3))
    min_pass_at_3 = float(gate_cfg.get("min_pass_at_3", 0.85))
    min_reduction = float(gate_cfg.get("min_repair_round_reduction_vs_rust", 0.30))
    max_repeated_problems = int(gate_cfg.get("max_repeated_error_code_problems", 3))
    min_kill_rate_pct = float(gate_cfg.get("min_core_contract_kill_rate", 0.80)) * 100.0

    problems_meta = manifest.get("problems", [])
    holdout_ids = {
        p["id"] for p in problems_meta if isinstance(p, dict) and p.get("third_party_holdout")
    }
    core_contract_ids = {
        p["id"] for p in problems_meta if isinstance(p, dict) and p.get("core_contract")
    }

    seen_categories = list(STANDARD_CATEGORIES)
    for t in trials:
        cat = t.get("category")
        if isinstance(cat, str) and cat and cat not in seen_categories:
            seen_categories.append(cat)

    models = sorted({str(t.get("model", "unknown")) for t in trials})
    faro_trials = [t for t in trials if t.get("lang") == "faro"]
    rust_trials = [t for t in trials if t.get("lang") == "rust"]
    zig_trials = [t for t in trials if t.get("lang") == "zig"]

    by_lang: dict[str, dict[str, Any]] = {
        "faro": _compute_lang_breakdown(
            faro_trials, seen_categories, models, holdout_ids, max_rounds
        ),
        "rust": _compute_lang_breakdown(
            rust_trials, seen_categories, models, holdout_ids, max_rounds
        ),
    }
    if zig_trials:
        by_lang["zig"] = _compute_lang_breakdown(
            zig_trials, seen_categories, models, holdout_ids, max_rounds
        )

    by_category = {
        cat: {
            "faro": _summarize_trials(
                [t for t in faro_trials if t.get("category") == cat], max_rounds
            ),
            "rust": _summarize_trials(
                [t for t in rust_trials if t.get("category") == cat], max_rounds
            ),
            **({"zig": _summarize_trials([t for t in zig_trials if t.get("category") == cat], max_rounds)} if zig_trials else {}),
        }
        for cat in seen_categories
    }

    by_holdout = {
        bucket: {
            "faro": _summarize_trials(
                [
                    t
                    for t in faro_trials
                    if (_is_holdout(t, holdout_ids) if bucket == "holdout" else not _is_holdout(t, holdout_ids))
                ],
                max_rounds,
            ),
            "rust": _summarize_trials(
                [
                    t
                    for t in rust_trials
                    if (_is_holdout(t, holdout_ids) if bucket == "holdout" else not _is_holdout(t, holdout_ids))
                ],
                max_rounds,
            ),
            **(
                {
                    "zig": _summarize_trials(
                        [
                            t
                            for t in zig_trials
                            if (_is_holdout(t, holdout_ids) if bucket == "holdout" else not _is_holdout(t, holdout_ids))
                        ],
                        max_rounds,
                    )
                }
                if zig_trials
                else {}
            ),
        }
        for bucket in ("holdout", "non_holdout")
    }

    by_model = {
        model: {
            "faro": _summarize_trials(
                [t for t in faro_trials if t.get("model") == model], max_rounds
            ),
            "rust": _summarize_trials(
                [t for t in rust_trials if t.get("model") == model], max_rounds
            ),
            **(
                {
                    "zig": _summarize_trials(
                        [t for t in zig_trials if t.get("model") == model], max_rounds
                    )
                }
                if zig_trials
                else {}
            ),
        }
        for model in models
    }

    error_counts: Counter[str] = Counter()
    faro_problems_by_code: dict[str, set[str]] = defaultdict(set)

    for trial in trials:
        pid = str(trial.get("problem_id", ""))
        is_faro = trial.get("lang") == "faro"
        for rnd in trial.get("rounds", []) or []:
            if not isinstance(rnd, dict) or rnd.get("ok"):
                continue
            for code in rnd.get("error_codes", []) or []:
                if isinstance(code, str) and code:
                    error_counts[code] += 1
                    if is_faro and pid:
                        faro_problems_by_code[code].add(pid)

    error_code_histogram = dict(error_counts.most_common())
    rustism_histogram = {
        code: count
        for code, count in error_code_histogram.items()
        if code.startswith("E_RUSTISM_")
    }

    total_estimated_tokens = sum(int(t.get("estimated_tokens") or 0) for t in trials)
    estimated_tokens_by_lang = {
        lang: data["estimated_tokens"] for lang, data in by_lang.items()
    }

    reasons: list[str] = []
    faro_summary = by_lang["faro"]
    rust_summary = by_lang["rust"]

    # Gate 1: faro_pass_at_3 >= min_pass_at_3 (0.85) AND >= rust_pass_at_3
    if faro_summary["total_trials"] == 0:
        gate_pass_at_3 = {
            "status": "INCOMPLETE",
            "actual": None,
            "faro_pass_at_3": None,
            "rust_pass_at_3": rust_summary["pass_at_3"] if rust_summary["total_trials"] else None,
            "threshold": min_pass_at_3,
        }
        reasons.append("No Faro trials present to evaluate pass@3.")
    else:
        f_p3 = faro_summary["pass_at_3"]
        r_p3 = rust_summary["pass_at_3"] if rust_summary["total_trials"] > 0 else None
        if f_p3 < min_pass_at_3:
            g1_status = "FAIL"
            reasons.append(
                f"Faro pass@3 {f_p3:.1%} is below threshold {min_pass_at_3:.1%}."
            )
        elif r_p3 is None:
            g1_status = "INCOMPLETE"
            reasons.append("Missing Rust baseline trials to compare pass@3.")
        elif f_p3 < r_p3:
            g1_status = "FAIL"
            reasons.append(
                f"Faro pass@3 ({f_p3:.1%}) is below Rust pass@3 ({r_p3:.1%})."
            )
        else:
            g1_status = "PASS"

        gate_pass_at_3 = {
            "status": g1_status,
            "actual": f_p3,
            "faro_pass_at_3": f_p3,
            "rust_pass_at_3": r_p3,
            "threshold": min_pass_at_3,
        }

    # Gate 2: faro_mean_repair_rounds_penalized <= (1.0 - min_reduction) * rust_mean_repair_rounds_penalized
    if faro_summary["total_trials"] == 0 or rust_summary["total_trials"] == 0:
        gate_repair_rounds_vs_rust = {
            "status": "INCOMPLETE",
            "faro_penalized_mean": faro_summary["mean_repair_rounds_penalized"],
            "rust_penalized_mean": rust_summary["mean_repair_rounds_penalized"],
            "max_allowed_faro_mean": None,
            "min_reduction": min_reduction,
            "actual_reduction": None,
        }
        if rust_summary["total_trials"] == 0:
            reasons.append("Missing Rust baseline trials for repair-round comparison.")
    else:
        f_mean = float(faro_summary["mean_repair_rounds_penalized"])
        r_mean = float(rust_summary["mean_repair_rounds_penalized"])
        if r_mean == 0.0:
            max_allowed = 0.0
            g2_ok = f_mean <= 0.0
            actual_reduction = 0.0 if g2_ok else None
        else:
            max_allowed = (1.0 - min_reduction) * r_mean
            g2_ok = f_mean <= max_allowed + 1e-9
            actual_reduction = (r_mean - f_mean) / r_mean
        if not g2_ok:
            reasons.append(
                f"Faro penalized mean repair rounds ({f_mean:.2f}) exceeds "
                f"{1.0 - min_reduction:.0%} of Rust ({max_allowed:.2f}, Rust={r_mean:.2f})."
            )
        gate_repair_rounds_vs_rust = {
            "status": "PASS" if g2_ok else "FAIL",
            "faro_penalized_mean": f_mean,
            "rust_penalized_mean": r_mean,
            "max_allowed_faro_mean": max_allowed,
            "min_reduction": min_reduction,
            "actual_reduction": actual_reduction,
        }

    # Gate 3: No Faro error code in > max_repeated_error_code_problems (3) distinct problems
    error_code_problem_counts = {
        code: len(pids)
        for code, pids in sorted(
            faro_problems_by_code.items(),
            key=lambda kv: (-len(kv[1]), kv[0]),
        )
    }
    flagged_error_codes = [
        {
            "code": code,
            "problem_count": len(pids),
            "problem_ids": sorted(pids),
            "action": "spec_revision_required",
        }
        for code, pids in sorted(
            faro_problems_by_code.items(),
            key=lambda kv: (-len(kv[1]), kv[0]),
        )
        if len(pids) > max_repeated_problems
    ]
    if faro_summary["total_trials"] == 0:
        gate_repeated_error_codes = {
            "status": "INCOMPLETE",
            "threshold": max_repeated_problems,
            "spec_revision_required": False,
            "flagged_error_codes": [],
            "error_code_problem_counts": {},
        }
    elif flagged_error_codes:
        gate_repeated_error_codes = {
            "status": "FAIL",
            "threshold": max_repeated_problems,
            "spec_revision_required": True,
            "flagged_error_codes": flagged_error_codes,
            "error_code_problem_counts": error_code_problem_counts,
        }
        flagged_desc = ", ".join(
            f"{item['code']} ({item['problem_count']} problems)"
            for item in flagged_error_codes
        )
        reasons.append(
            f"spec_revision_required: Faro error code(s) occurred in > {max_repeated_problems} distinct problems: {flagged_desc}."
        )
    else:
        gate_repeated_error_codes = {
            "status": "PASS",
            "threshold": max_repeated_problems,
            "spec_revision_required": False,
            "flagged_error_codes": [],
            "error_code_problem_counts": error_code_problem_counts,
        }

    # Gate 4: Core contract mutation kill rate >= 80.0% across passing Faro core_contract trials
    core_faro_trials = [t for t in faro_trials if _is_core_contract(t, core_contract_ids)]
    core_passing = [t for t in core_faro_trials if t.get("passed")]
    raw_core_rates = [_trial_kill_rate(t) for t in core_passing]
    measured_core_rates = [rate for rate in raw_core_rates if rate is not None]

    if not core_faro_trials:
        gate_core_contract_kill_rate = {
            "status": "INCOMPLETE",
            "actual": None,
            "threshold_pct": min_kill_rate_pct,
            "core_trials": 0,
            "core_passed": 0,
            "measured_trials": 0,
        }
        reasons.append("No core_contract Faro trials present to evaluate kill rate.")
    elif measured_core_rates:
        # When verification ran (at least one measured kill rate), missing rates on passing
        # core_contract trials indicate omitted contracts and count as 0.0% rather than being skipped.
        effective_rates = [0.0 if rate is None else rate for rate in raw_core_rates]
        mean_kill_rate = sum(effective_rates) / len(core_passing)
        g4_ok = mean_kill_rate >= min_kill_rate_pct - 1e-9
        if not g4_ok:
            reasons.append(
                f"Core contract mean kill rate {mean_kill_rate:.1f}% is below threshold {min_kill_rate_pct:.1f}%."
            )
        gate_core_contract_kill_rate = {
            "status": "PASS" if g4_ok else "FAIL",
            "actual": mean_kill_rate,
            "threshold_pct": min_kill_rate_pct,
            "core_trials": len(core_faro_trials),
            "core_passed": len(core_passing),
            "measured_trials": len(measured_core_rates),
        }
    elif core_passing:
        gate_core_contract_kill_rate = {
            "status": "INCOMPLETE",
            "actual": None,
            "threshold_pct": min_kill_rate_pct,
            "core_trials": len(core_faro_trials),
            "core_passed": len(core_passing),
            "measured_trials": 0,
        }
        reasons.append("Passing core_contract trials have no contract_kill_rate_pct measurements.")
    else:
        gate_core_contract_kill_rate = {
            "status": "FAIL",
            "actual": 0.0,
            "threshold_pct": min_kill_rate_pct,
            "core_trials": len(core_faro_trials),
            "core_passed": 0,
            "measured_trials": 0,
        }
        reasons.append("No core_contract Faro trials passed (kill rate 0.0%).")

    gates = {
        "gate_pass_at_3": gate_pass_at_3,
        "gate_repair_rounds_vs_rust": gate_repair_rounds_vs_rust,
        "gate_repeated_error_codes": gate_repeated_error_codes,
        "gate_core_contract_kill_rate": gate_core_contract_kill_rate,
    }

    statuses = [g["status"] for g in gates.values()]
    if "FAIL" in statuses:
        verdict = "FAIL"
    elif "INCOMPLETE" in statuses:
        verdict = "INCOMPLETE"
    else:
        verdict = "PASS"
        reasons.append("All Phase 0b §12.2 gate conditions satisfied.")

    return {
        "verdict": verdict,
        "reasons": reasons,
        "max_rounds": max_rounds,
        "gates": gates,
        "by_lang": by_lang,
        "by_category": by_category,
        "by_holdout": by_holdout,
        "by_model": by_model,
        "error_code_histogram": error_code_histogram,
        "rustism_histogram": rustism_histogram,
        "total_estimated_tokens": total_estimated_tokens,
        "estimated_tokens_by_lang": estimated_tokens_by_lang,
    }


def _fmt_pct(val: float | None) -> str:
    if val is None:
        return "n/a"
    return f"{val * 100:.1f}%"


def _fmt_pct_100(val: float | None) -> str:
    if val is None:
        return "n/a"
    return f"{val:.1f}%"


def _fmt_num(val: float | None) -> str:
    if val is None:
        return "n/a"
    return f"{val:.2f}"


def render_markdown(report: dict[str, Any]) -> str:
    """Render a Phase 0b gate report dict as human-readable Markdown."""
    lines: list[str] = [
        "# Phase 0b Evaluation & Gate Report",
        "",
        f"**Overall Verdict:** `{report['verdict']}`",
        "",
    ]

    for reason in report.get("reasons", []):
        lines.append(f"- {reason}")
    lines.append("")

    gates = report["gates"]
    g1 = gates["gate_pass_at_3"]
    g2 = gates["gate_repair_rounds_vs_rust"]
    g3 = gates["gate_repeated_error_codes"]
    g4 = gates["gate_core_contract_kill_rate"]

    lines.extend(
        [
            "## Gate Summary (§12.2)",
            "",
            "| Gate | Criterion | Result | Status |",
            "|---|---|---|---|",
            (
                f"| Pass@3 | Faro pass@3 >= {_fmt_pct(g1['threshold'])} & >= Rust | "
                f"Faro {_fmt_pct(g1['faro_pass_at_3'])} vs Rust {_fmt_pct(g1['rust_pass_at_3'])} | {g1['status']} |"
            ),
            (
                f"| Repair Rounds vs Rust | Faro <= {1.0 - g2['min_reduction']:.0%} of Rust penalized mean | "
                f"{_fmt_num(g2['faro_penalized_mean'])} vs {_fmt_num(g2['rust_penalized_mean'])} | {g2['status']} |"
            ),
            (
                f"| Repeated Error Codes | No Faro code in > {g3['threshold']} distinct problems | "
                f"{len(g3['flagged_error_codes'])} flagged | {g3['status']} |"
            ),
            (
                f"| Core Contract Kill Rate | Mean kill rate >= {_fmt_pct_100(g4['threshold_pct'])} | "
                f"{_fmt_pct_100(g4['actual'])} ({g4['core_passed']}/{g4['core_trials']} passed) | {g4['status']} |"
            ),
            "",
            "## Breakdown by Language & Category",
            "",
            "| Lang | Category | Trials | Passed | Pass@1 | Pass@3 | Mean Repair (Passed) | Mean Repair (Penalized) | Est. Tokens |",
            "|---|---|---:|---:|---:|---:|---:|---:|---:|",
        ]
    )

    for lang, lang_data in report["by_lang"].items():
        lines.append(
            f"| {lang} | **overall** | {lang_data['total_trials']} | {lang_data['passed_trials']} | "
            f"{_fmt_pct(lang_data['pass_at_1'])} | {_fmt_pct(lang_data['pass_at_3'])} | "
            f"{_fmt_num(lang_data['mean_repair_rounds_passed'])} | {_fmt_num(lang_data['mean_repair_rounds_penalized'])} | "
            f"{lang_data['estimated_tokens']} |"
        )
        for cat, cat_data in lang_data["by_category"].items():
            lines.append(
                f"| {lang} | {cat} | {cat_data['total_trials']} | {cat_data['passed_trials']} | "
                f"{_fmt_pct(cat_data['pass_at_1'])} | {_fmt_pct(cat_data['pass_at_3'])} | "
                f"{_fmt_num(cat_data['mean_repair_rounds_passed'])} | {_fmt_num(cat_data['mean_repair_rounds_penalized'])} | "
                f"{cat_data['estimated_tokens']} |"
            )

    lines.extend(
        [
            "",
            "## Holdout Breakdown",
            "",
            "| Lang | Split | Trials | Passed | Pass@1 | Pass@3 | Mean Repair (Penalized) |",
            "|---|---|---:|---:|---:|---:|---:|",
        ]
    )
    for lang, lang_data in report["by_lang"].items():
        for split in ("holdout", "non_holdout"):
            sdata = lang_data["by_holdout"][split]
            lines.append(
                f"| {lang} | {split} | {sdata['total_trials']} | {sdata['passed_trials']} | "
                f"{_fmt_pct(sdata['pass_at_1'])} | {_fmt_pct(sdata['pass_at_3'])} | "
                f"{_fmt_num(sdata['mean_repair_rounds_penalized'])} |"
            )

    lines.extend(
        [
            "",
            "## Token Usage & Diagnostics",
            "",
            f"- Total estimated tokens: {report['total_estimated_tokens']}",
        ]
    )

    if g3["flagged_error_codes"]:
        lines.extend(
            [
                "",
                "### Spec Revision Flags (Error Codes in > 3 Distinct Problems)",
                "",
                "| Error Code | Distinct Problems | Action | Problem IDs |",
                "|---|---:|---|---|",
            ]
        )
        for item in g3["flagged_error_codes"]:
            lines.append(
                f"| `{item['code']}` | {item['problem_count']} | `{item['action']}` | {', '.join(item['problem_ids'])} |"
            )

    hist = report["error_code_histogram"]
    if hist:
        lines.extend(
            [
                "",
                "| Error Code | Failed-Round Count | Distinct Faro Problems | Rustism |",
                "|---|---:|---:|---|",
            ]
        )
        prob_counts = g3.get("error_code_problem_counts", {})
        for code, count in list(hist.items())[:20]:
            is_rustism = "yes" if code.startswith("E_RUSTISM_") else "no"
            lines.append(
                f"| `{code}` | {count} | {prob_counts.get(code, 0)} | {is_rustism} |"
            )
    else:
        lines.append("- No failed-round error codes recorded.")

    lines.append("")
    return "\n".join(lines)


def _load_trials_jsonl(path: Path) -> list[dict]:
    trials: list[dict] = []
    for line in path.read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if not line:
            continue
        trials.append(json.loads(line))
    return trials


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="Generate Phase 0b Gate Report from trials JSONL.")
    ap.add_argument("--trials", type=Path, required=True, help="Path to trials.jsonl")
    ap.add_argument("--manifest", type=Path, default=DEFAULT_MANIFEST_PATH)
    ap.add_argument("--out-md", type=Path, default=None)
    ap.add_argument("--out-json", type=Path, default=None)
    args = ap.parse_args(argv)

    manifest = json.loads(args.manifest.read_text(encoding="utf-8"))
    trials = _load_trials_jsonl(args.trials)
    report = compute_phase0b_gate_report(trials, manifest)
    markdown = render_markdown(report)

    if args.out_md is not None:
        args.out_md.parent.mkdir(parents=True, exist_ok=True)
        args.out_md.write_text(markdown, encoding="utf-8")
    if args.out_json is not None:
        args.out_json.parent.mkdir(parents=True, exist_ok=True)
        args.out_json.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")

    print(markdown)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

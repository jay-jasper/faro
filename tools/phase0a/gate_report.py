"""Phase 0a gate evaluation math and Markdown/JSON report generator."""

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
DEFAULT_MANIFEST_PATH = REPO_ROOT / "bench" / "phase0a" / "manifest.json"
STANDARD_CATEGORIES = ("parsers", "graphs", "ui")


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
        }

    pass_1_count = 0
    pass_3_count = 0
    passed_rounds: list[int] = []
    penalized_rounds: list[int] = []
    pass_3_limit = min(3, max_rounds) if max_rounds > 0 else 0

    for trial in trials:
        rr = _trial_repair_rounds(trial)
        penalized_rounds.append(_trial_penalized_rounds(trial, max_rounds))
        if trial.get("passed") and rr is not None:
            passed_rounds.append(rr)
            if rr == 0:
                pass_1_count += 1
            if rr <= pass_3_limit:
                pass_3_count += 1

    mean_passed = (
        sum(passed_rounds) / len(passed_rounds) if passed_rounds else None
    )
    mean_penalized = sum(penalized_rounds) / total

    return {
        "total_trials": total,
        "passed_trials": len(passed_rounds),
        "pass_at_1": pass_1_count / total,
        "pass_at_3": pass_3_count / total,
        "mean_repair_rounds_passed": mean_passed,
        "mean_repair_rounds_penalized": mean_penalized,
    }


def _compute_lang_breakdown(
    trials: list[dict],
    categories: list[str],
    models: list[str],
    max_rounds: int,
) -> dict[str, Any]:
    summary = _summarize_trials(trials, max_rounds)
    summary["by_category"] = {
        cat: _summarize_trials([t for t in trials if t.get("category") == cat], max_rounds)
        for cat in categories
    }
    summary["by_model"] = {
        model: _summarize_trials([t for t in trials if t.get("model") == model], max_rounds)
        for model in models
    }
    return summary


_RULE_FAMILY_CATEGORIES: dict[str, tuple[str, ...] | None] = {
    "§4.4 views": ("parsers",),
    "§4.6 Store+Handle": ("graphs",),
    "§4.2/§4.4 ownership": ("parsers", "graphs"),
    "§5.7 safety": None,
}


def _applicable_trials_for_family(
    family: str,
    category_counts: Counter[str],
    total_faro: int,
) -> int:
    cats = _RULE_FAMILY_CATEGORIES.get(family)
    if cats is None:
        return total_faro
    return sum(category_counts.get(cat, 0) for cat in cats)


def _compute_workaround_summary(
    faro_trials: list[dict],
    threshold: float,
) -> dict[str, Any]:
    total_faro = len(faro_trials)
    category_counts: Counter[str] = Counter(
        str(t.get("category", "")) for t in faro_trials if t.get("category")
    )
    family_trials: dict[str, int] = defaultdict(int)
    family_occ: dict[str, int] = defaultdict(int)
    pattern_trials: dict[str, int] = defaultdict(int)
    pattern_occ: dict[str, int] = defaultdict(int)
    pattern_family: dict[str, str] = {}

    for trial in faro_trials:
        seen_families: set[str] = set()
        seen_patterns: set[str] = set()
        for finding in trial.get("workarounds", []) or []:
            if not isinstance(finding, dict):
                continue
            family = str(finding.get("rule_family", "unknown"))
            pattern = str(finding.get("pattern", "unknown"))
            count = int(finding.get("count", 1))
            family_occ[family] += count
            pattern_occ[pattern] += count
            pattern_family[pattern] = family
            seen_families.add(family)
            seen_patterns.add(pattern)
        for fam in seen_families:
            family_trials[fam] += 1
        for pat in seen_patterns:
            pattern_trials[pat] += 1

    by_rule_family: dict[str, dict[str, Any]] = {}
    for fam in sorted(family_trials):
        affected = family_trials[fam]
        applicable = _applicable_trials_for_family(fam, category_counts, total_faro)
        applicable_freq = affected / applicable if applicable > 0 else 0.0
        overall_freq = affected / total_faro if total_faro > 0 else 0.0
        by_rule_family[fam] = {
            "affected_trials": affected,
            "applicable_trials": applicable,
            "total_occurrences": family_occ[fam],
            "applicable_frequency": applicable_freq,
            "overall_frequency": overall_freq,
            "frequency": applicable_freq,
            "flagged": applicable_freq >= threshold,
        }

    by_pattern: dict[str, dict[str, Any]] = {}
    for pat in sorted(pattern_trials):
        affected = pattern_trials[pat]
        fam = pattern_family[pat]
        applicable = _applicable_trials_for_family(fam, category_counts, total_faro)
        applicable_freq = affected / applicable if applicable > 0 else 0.0
        overall_freq = affected / total_faro if total_faro > 0 else 0.0
        by_pattern[pat] = {
            "rule_family": fam,
            "affected_trials": affected,
            "applicable_trials": applicable,
            "total_occurrences": pattern_occ[pat],
            "applicable_frequency": applicable_freq,
            "overall_frequency": overall_freq,
            "frequency": applicable_freq,
            "flagged": applicable_freq >= threshold,
        }

    flagged_families = sorted(
        fam for fam, info in by_rule_family.items() if info["flagged"]
    )
    return {
        "threshold": threshold,
        "total_faro_trials": total_faro,
        "by_rule_family": by_rule_family,
        "by_pattern": by_pattern,
        "flagged_families": flagged_families,
    }


def compute_gate_report(trials: list[dict], manifest: dict) -> dict[str, Any]:
    """Compute Phase 0a metrics, workaround summaries, and §12.1 gate verdict."""
    gate_cfg = manifest.get("gate", {})
    max_rounds = int(gate_cfg.get("max_repair_rounds", 3))
    min_pass_at_3 = float(gate_cfg.get("min_pass_at_3", 0.85))
    rust_categories = list(
        gate_cfg.get("rust_baseline_categories", ["parsers", "graphs"])
    )
    workaround_threshold = float(gate_cfg.get("workaround_flag_threshold", 0.20))

    seen_categories = list(STANDARD_CATEGORIES)
    for t in trials:
        cat = t.get("category")
        if isinstance(cat, str) and cat and cat not in seen_categories:
            seen_categories.append(cat)

    models = sorted({str(t.get("model", "unknown")) for t in trials})
    faro_trials = [t for t in trials if t.get("lang") == "faro"]
    rust_trials = [t for t in trials if t.get("lang") == "rust"]

    by_lang = {
        "faro": _compute_lang_breakdown(faro_trials, seen_categories, models, max_rounds),
        "rust": _compute_lang_breakdown(rust_trials, seen_categories, models, max_rounds),
    }

    by_category = {
        cat: {
            "faro": _summarize_trials(
                [t for t in faro_trials if t.get("category") == cat], max_rounds
            ),
            "rust": _summarize_trials(
                [t for t in rust_trials if t.get("category") == cat], max_rounds
            ),
        }
        for cat in seen_categories
    }

    by_model = {
        model: {
            "faro": _summarize_trials(
                [t for t in faro_trials if t.get("model") == model], max_rounds
            ),
            "rust": _summarize_trials(
                [t for t in rust_trials if t.get("model") == model], max_rounds
            ),
        }
        for model in models
    }

    error_counts: Counter[str] = Counter()
    total_patches = 0
    verified_patches = 0
    for trial in trials:
        for rnd in trial.get("rounds", []) or []:
            if not isinstance(rnd, dict):
                continue
            total_patches += int(rnd.get("total_patch_count", 0))
            verified_patches += int(rnd.get("verified_patch_count", 0))
            if not rnd.get("ok"):
                for code in rnd.get("error_codes", []) or []:
                    if isinstance(code, str) and code:
                        error_counts[code] += 1

    error_code_histogram = dict(error_counts.most_common())
    rustism_histogram = {
        code: count
        for code, count in error_code_histogram.items()
        if code.startswith("E_RUSTISM_")
    }
    verified_patch_stats = {
        "total_patches": total_patches,
        "verified_patches": verified_patches,
        "verification_rate": (
            verified_patches / total_patches if total_patches > 0 else None
        ),
    }

    workaround_summary = _compute_workaround_summary(faro_trials, workaround_threshold)

    # Gate 1: faro_pass_at_3 >= min_pass_at_3
    reasons: list[str] = []
    faro_summary = by_lang["faro"]
    if faro_summary["total_trials"] == 0:
        gate_pass_at_3 = {
            "status": "INCOMPLETE",
            "actual": None,
            "threshold": min_pass_at_3,
        }
        reasons.append("No Faro trials present to evaluate pass@3.")
    else:
        actual_p3 = faro_summary["pass_at_3"]
        ok_p3 = actual_p3 >= min_pass_at_3
        gate_pass_at_3 = {
            "status": "PASS" if ok_p3 else "FAIL",
            "actual": actual_p3,
            "threshold": min_pass_at_3,
        }
        if not ok_p3:
            reasons.append(
                f"Faro pass@3 {actual_p3:.1%} is below threshold {min_pass_at_3:.1%}."
            )

    # Gate 2: Faro penalized mean repair rounds <= Rust penalized mean repair rounds
    cat_comparisons: dict[str, dict[str, Any]] = {}
    any_rust_fail = False
    any_rust_incomplete = False

    for cat in rust_categories:
        f_cat = _summarize_trials(
            [t for t in faro_trials if t.get("category") == cat], max_rounds
        )
        r_cat = _summarize_trials(
            [t for t in rust_trials if t.get("category") == cat], max_rounds
        )
        if f_cat["total_trials"] == 0 and r_cat["total_trials"] == 0:
            status = "INCOMPLETE"
            any_rust_incomplete = True
            cat_comparisons[cat] = {
                "status": status,
                "faro_penalized_mean": f_cat["mean_repair_rounds_penalized"],
                "rust_penalized_mean": r_cat["mean_repair_rounds_penalized"],
            }
            reasons.append(f"Missing both Faro and Rust baseline trials for category '{cat}'.")
        elif f_cat["total_trials"] == 0 or r_cat["total_trials"] == 0:
            status = "pending_rust_baseline" if r_cat["total_trials"] == 0 else "INCOMPLETE"
            any_rust_incomplete = True
            cat_comparisons[cat] = {
                "status": status,
                "faro_penalized_mean": f_cat["mean_repair_rounds_penalized"],
                "rust_penalized_mean": r_cat["mean_repair_rounds_penalized"],
            }
            if r_cat["total_trials"] == 0:
                reasons.append(f"Missing Rust baseline trials for category '{cat}'.")
            else:
                reasons.append(f"Missing Faro trials for category '{cat}'.")
        else:
            f_mean = f_cat["mean_repair_rounds_penalized"]
            r_mean = r_cat["mean_repair_rounds_penalized"]
            cat_ok = f_mean <= r_mean
            if not cat_ok:
                any_rust_fail = True
                reasons.append(
                    f"Category '{cat}': Faro penalized repair rounds ({f_mean:.2f}) > Rust ({r_mean:.2f})."
                )
            cat_comparisons[cat] = {
                "status": "PASS" if cat_ok else "FAIL",
                "faro_penalized_mean": f_mean,
                "rust_penalized_mean": r_mean,
            }

    f_combined = _summarize_trials(
        [t for t in faro_trials if t.get("category") in rust_categories], max_rounds
    )
    r_combined = _summarize_trials(
        [t for t in rust_trials if t.get("category") in rust_categories], max_rounds
    )
    if (
        any_rust_incomplete
        or f_combined["total_trials"] == 0
        or r_combined["total_trials"] == 0
    ):
        combined_cmp = {
            "status": "INCOMPLETE",
            "faro_penalized_mean": f_combined["mean_repair_rounds_penalized"],
            "rust_penalized_mean": r_combined["mean_repair_rounds_penalized"],
        }
        if not any_rust_incomplete:
            any_rust_incomplete = True
            reasons.append("Missing combined Faro/Rust baseline trials.")
    else:
        f_comb_mean = f_combined["mean_repair_rounds_penalized"]
        r_comb_mean = r_combined["mean_repair_rounds_penalized"]
        comb_ok = f_comb_mean <= r_comb_mean
        if not comb_ok:
            any_rust_fail = True
            reasons.append(
                f"Combined Rust-compared categories: Faro penalized repair rounds ({f_comb_mean:.2f}) > Rust ({r_comb_mean:.2f})."
            )
        combined_cmp = {
            "status": "PASS" if comb_ok else "FAIL",
            "faro_penalized_mean": f_comb_mean,
            "rust_penalized_mean": r_comb_mean,
        }

    if any_rust_fail:
        gate2_status = "FAIL"
    elif any_rust_incomplete:
        gate2_status = "INCOMPLETE"
    else:
        gate2_status = "PASS"

    gate_repair_rounds_vs_rust = {
        "status": gate2_status,
        "categories": cat_comparisons,
        "combined": combined_cmp,
    }

    # Gate 3: No workaround rule family exceeds threshold
    if faro_summary["total_trials"] == 0:
        gate_workarounds = {
            "status": "INCOMPLETE",
            "threshold": workaround_threshold,
            "flagged_families": [],
        }
    elif workaround_summary["flagged_families"]:
        gate_workarounds = {
            "status": "FAIL",
            "threshold": workaround_threshold,
            "flagged_families": workaround_summary["flagged_families"],
        }
        reasons.append(
            "Workaround rule family threshold exceeded: "
            + ", ".join(workaround_summary["flagged_families"])
        )
    else:
        gate_workarounds = {
            "status": "PASS",
            "threshold": workaround_threshold,
            "flagged_families": [],
        }

    gates = {
        "gate_pass_at_3": gate_pass_at_3,
        "gate_repair_rounds_vs_rust": gate_repair_rounds_vs_rust,
        "gate_workarounds": gate_workarounds,
    }

    gate_statuses = [g["status"] for g in gates.values()]
    if "FAIL" in gate_statuses:
        verdict = "FAIL"
    elif "INCOMPLETE" in gate_statuses:
        verdict = "INCOMPLETE"
    else:
        verdict = "PASS"
        reasons.append("All Phase 0a §12.1 gate conditions satisfied.")

    return {
        "verdict": verdict,
        "reasons": reasons,
        "max_rounds": max_rounds,
        "gates": gates,
        "by_lang": by_lang,
        "by_category": by_category,
        "by_model": by_model,
        "error_code_histogram": error_code_histogram,
        "rustism_histogram": rustism_histogram,
        "verified_patch_stats": verified_patch_stats,
        "workaround_summary": workaround_summary,
    }


def _fmt_pct(val: float | None) -> str:
    if val is None:
        return "n/a"
    return f"{val * 100:.1f}%"


def _fmt_num(val: float | None) -> str:
    if val is None:
        return "n/a"
    return f"{val:.2f}"


def render_markdown(report: dict[str, Any]) -> str:
    """Render a Phase 0a gate report dict as human-readable Markdown."""
    lines: list[str] = [
        "# Phase 0a Evaluation & Gate Report",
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
    g3 = gates["gate_workarounds"]

    lines.extend(
        [
            "## Gate Summary (§12.1)",
            "",
            "| Gate | Criterion | Result | Status |",
            "|---|---|---|---|",
            f"| Pass@3 | Faro pass@3 >= {_fmt_pct(g1['threshold'])} | {_fmt_pct(g1['actual'])} | {g1['status']} |",
            f"| Repair Rounds vs Rust | Faro penalized mean <= Rust (per category & combined) | {_fmt_num(g2['combined']['faro_penalized_mean'])} vs {_fmt_num(g2['combined']['rust_penalized_mean'])} | {g2['status']} |",
            f"| Workarounds | No rule family >= {_fmt_pct(g3['threshold'])} | {len(g3['flagged_families'])} flagged | {g3['status']} |",
            "",
            "## Breakdown by Language & Category",
            "",
            "| Lang | Category | Trials | Passed | Pass@1 | Pass@3 | Mean Repair (Passed) | Mean Repair (Penalized) |",
            "|---|---|---:|---:|---:|---:|---:|---:|",
        ]
    )

    for lang in ("faro", "rust"):
        lang_data = report["by_lang"][lang]
        lines.append(
            f"| {lang} | **overall** | {lang_data['total_trials']} | {lang_data['passed_trials']} | "
            f"{_fmt_pct(lang_data['pass_at_1'])} | {_fmt_pct(lang_data['pass_at_3'])} | "
            f"{_fmt_num(lang_data['mean_repair_rounds_passed'])} | {_fmt_num(lang_data['mean_repair_rounds_penalized'])} |"
        )
        for cat, cat_data in lang_data["by_category"].items():
            lines.append(
                f"| {lang} | {cat} | {cat_data['total_trials']} | {cat_data['passed_trials']} | "
                f"{_fmt_pct(cat_data['pass_at_1'])} | {_fmt_pct(cat_data['pass_at_3'])} | "
                f"{_fmt_num(cat_data['mean_repair_rounds_passed'])} | {_fmt_num(cat_data['mean_repair_rounds_penalized'])} |"
            )

    lines.extend(
        [
            "",
            "## Faro vs Rust Repair Comparison",
            "",
            "| Scope | Faro Penalized Mean | Rust Penalized Mean | Status |",
            "|---|---:|---:|---|",
        ]
    )
    for cat, cmp_data in g2["categories"].items():
        lines.append(
            f"| {cat} | {_fmt_num(cmp_data['faro_penalized_mean'])} | "
            f"{_fmt_num(cmp_data['rust_penalized_mean'])} | {cmp_data['status']} |"
        )
    comb = g2["combined"]
    lines.append(
        f"| **combined** | {_fmt_num(comb['faro_penalized_mean'])} | "
        f"{_fmt_num(comb['rust_penalized_mean'])} | {comb['status']} |"
    )

    ws = report["workaround_summary"]
    lines.extend(
        [
            "",
            f"## Workaround Frequency (Faro trials: {ws['total_faro_trials']}, threshold: {_fmt_pct(ws['threshold'])})",
            "",
        ]
    )
    if ws["by_rule_family"]:
        lines.extend(
            [
                "| Rule Family | Affected / Applicable | Occurrences | Applicable Freq | Overall Freq | Flagged |",
                "|---|---:|---:|---:|---:|---|",
            ]
        )
        for fam, info in ws["by_rule_family"].items():
            lines.append(
                f"| {fam} | {info['affected_trials']}/{info['applicable_trials']} | {info['total_occurrences']} | "
                f"{_fmt_pct(info['applicable_frequency'])} | {_fmt_pct(info['overall_frequency'])} | "
                f"{'YES' if info['flagged'] else 'no'} |"
            )
    else:
        lines.append("No workaround patterns detected in Faro trials.")

    vp = report["verified_patch_stats"]
    lines.extend(
        [
            "",
            "## Diagnostics & Verified Patches",
            "",
            f"- Verified patches: {vp['verified_patches']}/{vp['total_patches']} ({_fmt_pct(vp['verification_rate'])})",
        ]
    )
    hist = report["error_code_histogram"]
    if hist:
        lines.extend(
            [
                "",
                "| Error Code | Failed-Round Count | Rustism |",
                "|---|---:|---|",
            ]
        )
        for code, count in list(hist.items())[:15]:
            is_rustism = "yes" if code.startswith("E_RUSTISM_") else "no"
            lines.append(f"| `{code}` | {count} | {is_rustism} |")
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
    ap = argparse.ArgumentParser(description="Generate Phase 0a Gate Report from trials JSONL.")
    ap.add_argument("--trials", type=Path, required=True, help="Path to trials.jsonl")
    ap.add_argument("--manifest", type=Path, default=DEFAULT_MANIFEST_PATH)
    ap.add_argument("--out-md", type=Path, default=None)
    ap.add_argument("--out-json", type=Path, default=None)
    args = ap.parse_args(argv)

    manifest = json.loads(args.manifest.read_text(encoding="utf-8"))
    trials = _load_trials_jsonl(args.trials)
    report = compute_gate_report(trials, manifest)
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

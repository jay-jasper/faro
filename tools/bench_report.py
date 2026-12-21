#!/usr/bin/env python3
"""Zero-dependency Phase 0a/0b empirical benchmark & LLM evaluation report pipeline."""

from __future__ import annotations

import argparse
from collections import Counter
from datetime import datetime, timezone
import json
from pathlib import Path
import re
from typing import Any

REPO_ROOT = Path(__file__).resolve().parents[1]

_TOKEN_RE = re.compile(r"[A-Za-z0-9_]+|[^\sA-Za-z0-9_]")
_USES_RE = re.compile(r"\buses\s*\[")
_CONTRACT_RE = re.compile(r"\bcontract\s*\{")
_UNSAFE_RE = re.compile(r"\bunsafe\b")

_PHASE0A_CATEGORY_ORDER = ("parsers", "graphs", "ui")
_PHASE0B_CATEGORY_ORDER = ("algorithms", "bare_metal", "services", "ui")


def analyze_source(src: str, lang: str) -> dict[str, int]:
    """Compute static code metrics for a Faro or Rust source string."""
    lines = src.splitlines()
    code_lines = [line for line in lines if (s := line.strip()) and not s.startswith("//")]
    non_comment_src = "\n".join(code_lines)

    code_loc = len(code_lines)
    tokens = len(_TOKEN_RE.findall(src))
    byte_size = len(src.encode("utf-8"))
    uses_count = len(_USES_RE.findall(non_comment_src)) if lang == "faro" else 0
    contract_count = len(_CONTRACT_RE.findall(non_comment_src)) if lang == "faro" else 0
    unsafe_count = len(_UNSAFE_RE.findall(non_comment_src))

    return {
        "code_loc": code_loc,
        "tokens": tokens,
        "bytes": byte_size,
        "uses_count": uses_count,
        "contract_count": contract_count,
        "unsafe_count": unsafe_count,
    }


def _safe_ratio(num: int | float, den: int | float) -> float | None:
    if den == 0:
        return None
    return num / den


def _safe_delta_pct(faro_val: int | float, rust_val: int | float) -> float | None:
    if rust_val == 0:
        return None
    return ((faro_val - rust_val) / rust_val) * 100.0


def _aggregate_task_metrics(tasks: list[dict[str, Any]]) -> dict[str, Any]:
    faro_totals = {
        "code_loc": sum(t["faro"]["code_loc"] for t in tasks),
        "tokens": sum(t["faro"]["tokens"] for t in tasks),
        "bytes": sum(t["faro"]["bytes"] for t in tasks),
        "uses_count": sum(t["faro"]["uses_count"] for t in tasks),
        "contract_count": sum(t["faro"]["contract_count"] for t in tasks),
        "unsafe_count": sum(t["faro"]["unsafe_count"] for t in tasks),
    }
    rust_totals = {
        "code_loc": sum(t["rust"]["code_loc"] for t in tasks),
        "tokens": sum(t["rust"]["tokens"] for t in tasks),
        "bytes": sum(t["rust"]["bytes"] for t in tasks),
        "unsafe_count": sum(t["rust"]["unsafe_count"] for t in tasks),
    }
    return {
        "task_count": len(tasks),
        "faro": faro_totals,
        "rust": rust_totals,
        "loc_ratio": _safe_ratio(faro_totals["code_loc"], rust_totals["code_loc"]),
        "token_ratio": _safe_ratio(faro_totals["tokens"], rust_totals["tokens"]),
        "byte_ratio": _safe_ratio(faro_totals["bytes"], rust_totals["bytes"]),
        "loc_delta_pct": _safe_delta_pct(faro_totals["code_loc"], rust_totals["code_loc"]),
        "token_delta_pct": _safe_delta_pct(faro_totals["tokens"], rust_totals["tokens"]),
        "byte_delta_pct": _safe_delta_pct(faro_totals["bytes"], rust_totals["bytes"]),
    }


def _ordered_categories(found: set[str], preferred: tuple[str, ...]) -> list[str]:
    ordered = [c for c in preferred if c in found]
    for c in sorted(found):
        if c not in ordered:
            ordered.append(c)
    return ordered


def collect_phase_baseline(repo_root: Path, phase: str) -> dict[str, Any]:
    """Collect static Faro vs Rust reference baseline metrics for phase0a or phase0b."""
    phase_dir = repo_root / "bench" / phase
    manifest_path = phase_dir / "manifest.json"
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    problems = list(manifest.get("problems", []))

    tasks: list[dict[str, Any]] = []
    for prob in problems:
        faro_path = phase_dir / prob["faro_reference"]
        rust_path = phase_dir / prob["rust_reference"]
        faro_metrics = analyze_source(faro_path.read_text(encoding="utf-8"), "faro")
        rust_metrics = analyze_source(rust_path.read_text(encoding="utf-8"), "rust")
        tasks.append(
            {
                "id": prob["id"],
                "title": prob.get("title", prob["id"]),
                "category": prob["category"],
                "core_contract": bool(prob.get("core_contract", False)),
                "third_party_holdout": bool(prob.get("third_party_holdout", False)),
                "faro": faro_metrics,
                "rust": rust_metrics,
                "loc_ratio": _safe_ratio(faro_metrics["code_loc"], rust_metrics["code_loc"]),
                "token_ratio": _safe_ratio(faro_metrics["tokens"], rust_metrics["tokens"]),
                "byte_ratio": _safe_ratio(faro_metrics["bytes"], rust_metrics["bytes"]),
            }
        )

    preferred = (
        _PHASE0A_CATEGORY_ORDER if phase == "phase0a" else _PHASE0B_CATEGORY_ORDER
    )
    categories = _ordered_categories({t["category"] for t in tasks}, preferred)
    by_category = {
        cat: _aggregate_task_metrics([t for t in tasks if t["category"] == cat])
        for cat in categories
    }
    overall = _aggregate_task_metrics(tasks)
    overall["core_contract_count"] = sum(1 for t in tasks if t["core_contract"])
    overall["third_party_holdout_count"] = sum(
        1 for t in tasks if t["third_party_holdout"]
    )

    return {
        "phase": phase,
        "version": manifest.get("version", phase),
        "gate": manifest.get("gate", {}),
        "overall": overall,
        "by_category": by_category,
        "tasks": tasks,
    }


def collect_audit_study_summary(repo_root: Path) -> dict[str, Any]:
    """Summarize the §12.3 Human Audit Study kit (`bench/audit_study/`)."""
    study_dir = repo_root / "bench" / "audit_study"
    defects_data = json.loads((study_dir / "defects.json").read_text(encoding="utf-8"))
    raw_modules = defects_data.get("modules", [])

    defects_by_kind: Counter[str] = Counter()
    modules: list[dict[str, Any]] = []

    for mod in raw_modules:
        faro_path = study_dir / mod["faro_file"]
        rust_path = study_dir / mod["rust_file"]
        faro_metrics = analyze_source(faro_path.read_text(encoding="utf-8"), "faro")
        rust_metrics = analyze_source(rust_path.read_text(encoding="utf-8"), "rust")
        mod_defects = list(mod.get("defects", []))
        mod_kinds: Counter[str] = Counter()
        for d in mod_defects:
            kind = str(d.get("kind", "unknown"))
            mod_kinds[kind] += 1
            defects_by_kind[kind] += 1

        modules.append(
            {
                "id": mod["id"],
                "title": mod.get("title", mod["id"]),
                "defect_count": len(mod_defects),
                "defects_by_kind": dict(sorted(mod_kinds.items())),
                "factual_four_questions": mod.get("factual_four_questions", {}),
                "faro": faro_metrics,
                "rust": rust_metrics,
            }
        )

    overall = _aggregate_task_metrics(modules)
    overall["module_count"] = len(modules)
    overall["total_defects"] = sum(m["defect_count"] for m in modules)

    return {
        "version": defects_data.get("version", "audit-study"),
        "gate": defects_data.get("gate", {}),
        "overall": overall,
        "defects_by_kind": dict(defects_by_kind.most_common()),
        "modules": modules,
    }


def load_jsonl(paths: Path | list[Path]) -> list[dict[str, Any]]:
    """Read JSONL trial records from one or more files."""
    path_list = [paths] if isinstance(paths, Path) else list(paths)
    records: list[dict[str, Any]] = []
    for path in path_list:
        for line_no, raw_line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            stripped = raw_line.strip()
            if not stripped:
                continue
            parsed = json.loads(stripped)
            if not isinstance(parsed, dict):
                raise ValueError(
                    f"Expected JSON object at {path}:{line_no}, got {type(parsed).__name__}"
                )
            records.append(parsed)
    return records


def _extract_repair_turns(trial: dict[str, Any]) -> tuple[bool, int | None, int]:
    """Return (passed, passed_repair_turns, penalized_repair_turns)."""
    passed = bool(trial.get("passed"))
    max_rounds = int(trial.get("max_rounds", 3))

    rr = trial.get("repair_rounds")
    if rr is None:
        rr = trial.get("passed_round")
    if rr is None and passed:
        rounds = trial.get("rounds") or []
        for idx, rnd in enumerate(rounds):
            if isinstance(rnd, dict) and rnd.get("ok"):
                rr = rnd.get("round", idx)
                break

    passed_turns = int(rr) if (passed and rr is not None) else None

    if trial.get("penalized_repair_rounds") is not None:
        penalized = int(trial["penalized_repair_rounds"])
    elif passed_turns is not None:
        penalized = passed_turns
    else:
        penalized = max_rounds + 1

    return passed, passed_turns, penalized


def _summarize_trial_group(trials: list[dict[str, Any]]) -> dict[str, Any]:
    total = len(trials)
    if total == 0:
        return {
            "total_trials": 0,
            "pass_at_1_count": 0,
            "pass_at_1": 0.0,
            "passed_trials": 0,
            "final_pass_rate": 0.0,
            "mean_repair_turns_passed": None,
            "mean_repair_turns_penalized": None,
            "top_diagnostics": [],
        }

    pass_at_1_count = 0
    passed_turns_list: list[int] = []
    penalized_turns_list: list[int] = []
    diag_counts: Counter[str] = Counter()
    token_values: list[int] = []

    for trial in trials:
        passed, passed_turns, penalized_turns = _extract_repair_turns(trial)
        penalized_turns_list.append(penalized_turns)

        if passed:
            if passed_turns is not None:
                passed_turns_list.append(passed_turns)
                if passed_turns == 0:
                    pass_at_1_count += 1
            else:
                passed_turns_list.append(0)
                pass_at_1_count += 1

        if trial.get("estimated_tokens") is not None:
            token_values.append(int(trial["estimated_tokens"]))

        for rnd in trial.get("rounds") or []:
            if not isinstance(rnd, dict) or rnd.get("ok") is True:
                continue
            for code in rnd.get("error_codes") or []:
                if isinstance(code, str) and code:
                    diag_counts[code] += 1

    passed_trials = len(passed_turns_list)
    top_diagnostics = [
        {"code": code, "count": count}
        for code, count in sorted(diag_counts.items(), key=lambda kv: (-kv[1], kv[0]))[:10]
    ]

    summary: dict[str, Any] = {
        "total_trials": total,
        "pass_at_1_count": pass_at_1_count,
        "pass_at_1": pass_at_1_count / total,
        "passed_trials": passed_trials,
        "final_pass_rate": passed_trials / total,
        "mean_repair_turns_passed": (
            sum(passed_turns_list) / passed_trials if passed_trials > 0 else None
        ),
        "mean_repair_turns_penalized": sum(penalized_turns_list) / total,
        "top_diagnostics": top_diagnostics,
    }
    if token_values:
        summary["mean_estimated_tokens"] = sum(token_values) / len(token_values)
    return summary


def summarize_phase0a_jsonl(trials: list[dict[str, Any]]) -> dict[str, Any]:
    """Compute per-model, per-language metrics and top diagnostic codes for Phase 0a JSONL."""
    models = sorted({str(t.get("model", "unknown")) for t in trials})
    langs = sorted({str(t.get("lang", "unknown")) for t in trials})

    by_model_lang: dict[str, dict[str, Any]] = {}
    for model in models:
        by_model_lang[model] = {}
        for lang in langs:
            subset = [
                t
                for t in trials
                if str(t.get("model", "unknown")) == model
                and str(t.get("lang", "unknown")) == lang
            ]
            if subset:
                by_model_lang[model][lang] = _summarize_trial_group(subset)

    overall = _summarize_trial_group(trials)
    return {
        "total_trials": len(trials),
        "models": models,
        "langs": langs,
        "overall": overall,
        "by_model_lang": by_model_lang,
        "top_diagnostics": overall["top_diagnostics"],
    }


def summarize_phase0b_jsonl(trials: list[dict[str, Any]]) -> dict[str, Any]:
    """Compute per-model, per-language, and per-category metrics for Phase 0b JSONL."""
    models = sorted({str(t.get("model", "unknown")) for t in trials})
    langs = sorted({str(t.get("lang", "unknown")) for t in trials})
    categories = _ordered_categories(
        {str(t.get("category", "unknown")) for t in trials if t.get("category")},
        _PHASE0B_CATEGORY_ORDER,
    )

    by_model_lang: dict[str, dict[str, Any]] = {}
    by_model_lang_category: dict[str, dict[str, dict[str, Any]]] = {}

    for model in models:
        by_model_lang[model] = {}
        by_model_lang_category[model] = {}
        for lang in langs:
            ml_subset = [
                t
                for t in trials
                if str(t.get("model", "unknown")) == model
                and str(t.get("lang", "unknown")) == lang
            ]
            if not ml_subset:
                continue
            by_model_lang[model][lang] = _summarize_trial_group(ml_subset)
            by_model_lang_category[model][lang] = {}
            for cat in categories:
                cat_subset = [
                    t for t in ml_subset if str(t.get("category", "unknown")) == cat
                ]
                if cat_subset:
                    by_model_lang_category[model][lang][cat] = _summarize_trial_group(
                        cat_subset
                    )

    overall = _summarize_trial_group(trials)
    return {
        "total_trials": len(trials),
        "models": models,
        "langs": langs,
        "categories": categories,
        "overall": overall,
        "by_model_lang": by_model_lang,
        "by_model_lang_category": by_model_lang_category,
        "top_diagnostics": overall["top_diagnostics"],
    }


def build_report_data(
    repo_root: Path = REPO_ROOT,
    phase0a_jsonl: Path | list[Path] | None = None,
    phase0b_jsonl: Path | list[Path] | None = None,
) -> dict[str, Any]:
    """Build the complete empirical benchmark report payload."""
    phase0a_baseline = collect_phase_baseline(repo_root, "phase0a")
    phase0b_baseline = collect_phase_baseline(repo_root, "phase0b")
    audit_study = collect_audit_study_summary(repo_root)

    live_phase0a = (
        summarize_phase0a_jsonl(load_jsonl(phase0a_jsonl)) if phase0a_jsonl else None
    )
    live_phase0b = (
        summarize_phase0b_jsonl(load_jsonl(phase0b_jsonl)) if phase0b_jsonl else None
    )

    return {
        "generated_at": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "phase0a_baseline": phase0a_baseline,
        "phase0b_baseline": phase0b_baseline,
        "audit_study": audit_study,
        "live_eval": {
            "phase0a": live_phase0a,
            "phase0b": live_phase0b,
        },
    }


def _fmt_ratio(val: float | None) -> str:
    return f"{val:.2f}x" if val is not None else "N/A"


def _fmt_delta_pct(val: float | None) -> str:
    if val is None:
        return "N/A"
    sign = "+" if val >= 0 else ""
    return f"{sign}{val:.1f}%"


def _fmt_pct(val: float | None) -> str:
    return f"{val:.1%}" if val is not None else "N/A"


def _fmt_float(val: float | None) -> str:
    return f"{val:.2f}" if val is not None else "N/A"


def _fmt_top_diags(diags: list[dict[str, Any]], limit: int = 5) -> str:
    if not diags:
        return "—"
    return ", ".join(f"`{d['code']}` ({d['count']})" for d in diags[:limit])


def _render_baseline_section(
    lines: list[str],
    title: str,
    baseline: dict[str, Any],
    notes: list[str] | None = None,
) -> None:
    overall = baseline["overall"]
    by_category = baseline["by_category"]
    tasks = baseline["tasks"]

    lines.extend([f"## {title}", ""])
    if notes:
        for note in notes:
            lines.append(f"- {note}")
        lines.append("")

    lines.extend(
        [
            "### Category & Overall Summary",
            "",
            "| Category | Tasks | Faro LOC | Rust LOC | LOC Ratio (F/R) | Faro Tokens | Rust Tokens | Token Ratio (F/R) | Faro Bytes | Rust Bytes | Faro `uses [` | Faro `contract {` | Rust `unsafe` |",
            "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|",
        ]
    )

    for cat, stats in by_category.items():
        f = stats["faro"]
        r = stats["rust"]
        lines.append(
            f"| `{cat}` | {stats['task_count']} | {f['code_loc']} | {r['code_loc']} | "
            f"{_fmt_ratio(stats['loc_ratio'])} ({_fmt_delta_pct(stats['loc_delta_pct'])}) | "
            f"{f['tokens']} | {r['tokens']} | "
            f"{_fmt_ratio(stats['token_ratio'])} ({_fmt_delta_pct(stats['token_delta_pct'])}) | "
            f"{f['bytes']} | {r['bytes']} | "
            f"{f['uses_count']} | {f['contract_count']} | {r['unsafe_count']} |"
        )

    f_all = overall["faro"]
    r_all = overall["rust"]
    lines.append(
        f"| **Total** | **{overall['task_count']}** | **{f_all['code_loc']}** | **{r_all['code_loc']}** | "
        f"**{_fmt_ratio(overall['loc_ratio'])} ({_fmt_delta_pct(overall['loc_delta_pct'])})** | "
        f"**{f_all['tokens']}** | **{r_all['tokens']}** | "
        f"**{_fmt_ratio(overall['token_ratio'])} ({_fmt_delta_pct(overall['token_delta_pct'])})** | "
        f"**{f_all['bytes']}** | **{r_all['bytes']}** | "
        f"**{f_all['uses_count']}** | **{f_all['contract_count']}** | **{r_all['unsafe_count']}** |"
    )

    lines.extend(
        [
            "",
            "### Per-Task Static Metrics",
            "",
            "| Task ID | Category | Faro LOC | Rust LOC | LOC Ratio | Faro Tokens | Rust Tokens | Token Ratio | Faro Bytes | Rust Bytes | Faro `uses [` | Faro `contract {` | Rust `unsafe` |",
            "|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|",
        ]
    )

    for task in tasks:
        f = task["faro"]
        r = task["rust"]
        lines.append(
            f"| `{task['id']}` | `{task['category']}` | {f['code_loc']} | {r['code_loc']} | "
            f"{_fmt_ratio(task['loc_ratio'])} | {f['tokens']} | {r['tokens']} | "
            f"{_fmt_ratio(task['token_ratio'])} | {f['bytes']} | {r['bytes']} | "
            f"{f['uses_count']} | {f['contract_count']} | {r['unsafe_count']} |"
        )
    lines.append("")


def _render_live_commands(lines: list[str]) -> None:
    lines.extend(
        [
            "### Running Live LLM Evaluations",
            "",
            "Run Phase 0a and Phase 0b against Gemini, OpenAI, or Anthropic, then feed the JSONL files back into `tools/bench_report.py`:",
            "",
            "```bash",
            "# 1. Gemini",
            "GEMINI_API_KEY=... python3 tools/phase0a/eval_runner.py --provider gemini --models gemini-2.5-pro --lang both --samples 5 --max-rounds 3 --out results/phase0a/gemini.jsonl",
            "GEMINI_API_KEY=... python3 tools/phase0b/eval_runner.py --provider gemini --models gemini-2.5-pro --lang both --samples 5 --max-rounds 3 --out results/phase0b/gemini.jsonl",
            "",
            "# 2. OpenAI",
            "OPENAI_API_KEY=... python3 tools/phase0a/eval_runner.py --provider openai --models gpt-4.1 --lang both --samples 5 --max-rounds 3 --out results/phase0a/openai.jsonl",
            "OPENAI_API_KEY=... python3 tools/phase0b/eval_runner.py --provider openai --models gpt-4.1 --lang both --samples 5 --max-rounds 3 --out results/phase0b/openai.jsonl",
            "",
            "# 3. Anthropic",
            "ANTHROPIC_API_KEY=... python3 tools/phase0a/eval_runner.py --provider anthropic --models claude-sonnet-4-20250514 --lang both --samples 5 --max-rounds 3 --out results/phase0a/anthropic.jsonl",
            "ANTHROPIC_API_KEY=... python3 tools/phase0b/eval_runner.py --provider anthropic --models claude-sonnet-4-20250514 --lang both --samples 5 --max-rounds 3 --out results/phase0b/anthropic.jsonl",
            "",
            "# 4. Generate combined empirical report",
            "python3 tools/bench_report.py --phase0a-jsonl results/phase0a/gemini.jsonl --phase0b-jsonl results/phase0b/gemini.jsonl --out docs/benchmarks/phase0a_0b_live_report.md",
            "```",
            "",
        ]
    )


def render_markdown_report(report: dict[str, Any]) -> str:
    """Render the complete empirical benchmark report as Markdown."""
    p0a = report["phase0a_baseline"]
    p0b = report["phase0b_baseline"]
    audit = report["audit_study"]
    live = report["live_eval"]

    p0a_all = p0a["overall"]
    p0b_all = p0b["overall"]
    audit_all = audit["overall"]

    lines: list[str] = [
        "# Phase 0a & Phase 0b Empirical Benchmark Report",
        "",
        f"- **Generated at:** `{report['generated_at']}`",
        f"- **Phase 0a Corpus:** {p0a_all['task_count']} paired tasks (`parsers`, `graphs`, `ui`)",
        f"- **Phase 0b Corpus:** {p0b_all['task_count']} paired tasks (`algorithms`, `bare_metal`, `services`, `ui`; {p0b_all['core_contract_count']} `@verify` core-contract tasks, {p0b_all['third_party_holdout_count']} third-party holdout tasks)",
        f"- **Human Audit Study Kit:** {audit_all['module_count']} paired modules, {audit_all['total_defects']} seeded defects",
        "",
        "## Executive Summary (Reference Baseline)",
        "",
        "| Suite | Tasks / Modules | Faro LOC | Rust LOC | LOC Ratio (F/R) | Faro Tokens | Rust Tokens | Token Ratio (F/R) | Faro `uses [` | Faro `contract {` | Rust `unsafe` |",
        "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|",
        (
            f"| Phase 0a (`{p0a['version']}`) | {p0a_all['task_count']} | {p0a_all['faro']['code_loc']} | {p0a_all['rust']['code_loc']} | "
            f"{_fmt_ratio(p0a_all['loc_ratio'])} ({_fmt_delta_pct(p0a_all['loc_delta_pct'])}) | "
            f"{p0a_all['faro']['tokens']} | {p0a_all['rust']['tokens']} | "
            f"{_fmt_ratio(p0a_all['token_ratio'])} ({_fmt_delta_pct(p0a_all['token_delta_pct'])}) | "
            f"{p0a_all['faro']['uses_count']} | {p0a_all['faro']['contract_count']} | {p0a_all['rust']['unsafe_count']} |"
        ),
        (
            f"| Phase 0b (`{p0b['version']}`) | {p0b_all['task_count']} | {p0b_all['faro']['code_loc']} | {p0b_all['rust']['code_loc']} | "
            f"{_fmt_ratio(p0b_all['loc_ratio'])} ({_fmt_delta_pct(p0b_all['loc_delta_pct'])}) | "
            f"{p0b_all['faro']['tokens']} | {p0b_all['rust']['tokens']} | "
            f"{_fmt_ratio(p0b_all['token_ratio'])} ({_fmt_delta_pct(p0b_all['token_delta_pct'])}) | "
            f"{p0b_all['faro']['uses_count']} | {p0b_all['faro']['contract_count']} | {p0b_all['rust']['unsafe_count']} |"
        ),
        (
            f"| Audit Study (`{audit['version']}`) | {audit_all['module_count']} | {audit_all['faro']['code_loc']} | {audit_all['rust']['code_loc']} | "
            f"{_fmt_ratio(audit_all['loc_ratio'])} ({_fmt_delta_pct(audit_all['loc_delta_pct'])}) | "
            f"{audit_all['faro']['tokens']} | {audit_all['rust']['tokens']} | "
            f"{_fmt_ratio(audit_all['token_ratio'])} ({_fmt_delta_pct(audit_all['token_delta_pct'])}) | "
            f"{audit_all['faro']['uses_count']} | {audit_all['faro']['contract_count']} | {audit_all['rust']['unsafe_count']} |"
        ),
        "",
        "> Static code LOC excludes blank lines and `//` comments; lexeme/token counts use `[A-Za-z0-9_]+|[^\\sA-Za-z0-9_]`; Rust `unsafe` counts `\x5cbunsafe\x5cb` outside comments (so `#![forbid(unsafe_code)]` is not counted).",
        "",
    ]

    _render_baseline_section(
        lines,
        "Phase 0a Reference Baseline (15 Tasks: Faro vs Rust)",
        p0a,
        notes=[
            f"Gate target: `min_pass_at_3 = {p0a.get('gate', {}).get('min_pass_at_3', 0.85):.0%}`, `max_repair_rounds = {p0a.get('gate', {}).get('max_repair_rounds', 3)}`.",
            "Faro reference solutions declare explicit capability boundaries without any `unsafe` blocks across all 15 tasks.",
        ],
    )

    _render_baseline_section(
        lines,
        "Phase 0b Reference Baseline (30 Tasks: Faro vs Rust)",
        p0b,
        notes=[
            f"Gate targets: `min_pass_at_3 = {p0b.get('gate', {}).get('min_pass_at_3', 0.85):.0%}`, `min_repair_round_reduction_vs_rust = {p0b.get('gate', {}).get('min_repair_round_reduction_vs_rust', 0.30):.0%}`, `min_core_contract_kill_rate = {p0b.get('gate', {}).get('min_core_contract_kill_rate', 0.80):.0%}`.",
            f"Includes {p0b_all['core_contract_count']} `@verify` core-contract tasks and {p0b_all['third_party_holdout_count']} third-party holdout tasks.",
        ],
    )

    # Human Audit Study section
    audit_gate = audit.get("gate", {})
    lines.extend(
        [
            "## Human Audit Study Kit Summary (`bench/audit_study/`)",
            "",
            f"- **Kit Version:** `{audit['version']}` ({audit_all['module_count']} modules, {audit_all['total_defects']} seeded defects)",
            f"- **Gate Parameters:** `min_reviewers = {audit_gate.get('min_reviewers', 6)}`, `max_time_ratio_vs_control = {audit_gate.get('max_time_ratio_vs_control', 0.50):.2f}`, `min_four_question_accuracy = {audit_gate.get('min_four_question_accuracy', 0.95):.0%}`",
            "",
            "### Seeded Defects by Kind",
            "",
            "| Defect Kind | Count |",
            "|---|---:|",
        ]
    )
    for kind, count in audit["defects_by_kind"].items():
        lines.append(f"| `{kind}` | {count} |")

    lines.extend(
        [
            "",
            "### Audit Study Modules & Ground-Truth Facts",
            "",
            "| Module | Title | Defects | Faro LOC / Tokens | Rust LOC / Tokens | Faro `uses [` / `contract {` | Rust `unsafe` | Alloc | Suspends | External Caps |",
            "|---|---|---:|---:|---:|---:|---:|---|---|---|",
        ]
    )
    for mod in audit["modules"]:
        f = mod["faro"]
        r = mod["rust"]
        fq = mod["factual_four_questions"]
        caps = ", ".join(fq.get("external_caps", [])) or "—"
        lines.append(
            f"| `{mod['id']}` | {mod['title']} | {mod['defect_count']} | "
            f"{f['code_loc']} / {f['tokens']} | {r['code_loc']} / {r['tokens']} | "
            f"{f['uses_count']} / {f['contract_count']} | {r['unsafe_count']} | "
            f"{'yes' if fq.get('alloc') else 'no'} | {'yes' if fq.get('suspends') else 'no'} | {caps} |"
        )
    lines.append("")

    # Live LLM Evaluation section
    lines.extend(["## Live LLM Evaluation", ""])

    has_p0a_live = live["phase0a"] is not None
    has_p0b_live = live["phase0b"] is not None

    if not has_p0a_live and not has_p0b_live:
        lines.extend(
            [
                "**Status:** Reference baseline only (no live LLM JSONL provided).",
                "",
            ]
        )
    else:
        if has_p0a_live:
            p0a_live = live["phase0a"]
            lines.extend(
                [
                    "### Phase 0a Live Results (Per Model & Language)",
                    "",
                    "| Model | Language | Trials | Pass@1 | Final Pass Rate | Mean Repair Turns (Passed) | Mean Repair Turns (Penalized) | Top Diagnostic Codes |",
                    "|---|---|---:|---:|---:|---:|---:|---|",
                ]
            )
            for model in p0a_live["models"]:
                for lang in p0a_live["langs"]:
                    stats = p0a_live["by_model_lang"].get(model, {}).get(lang)
                    if not stats:
                        continue
                    lines.append(
                        f"| `{model}` | `{lang}` | {stats['total_trials']} | "
                        f"{_fmt_pct(stats['pass_at_1'])} | {_fmt_pct(stats['final_pass_rate'])} | "
                        f"{_fmt_float(stats['mean_repair_turns_passed'])} | {_fmt_float(stats['mean_repair_turns_penalized'])} | "
                        f"{_fmt_top_diags(stats['top_diagnostics'])} |"
                    )
            lines.append("")
            if p0a_live["top_diagnostics"]:
                lines.extend(
                    [
                        "#### Phase 0a Top Diagnostic Codes (Overall)",
                        "",
                        "| Diagnostic Code | Failed-Round Count |",
                        "|---|---:|",
                    ]
                )
                for item in p0a_live["top_diagnostics"]:
                    lines.append(f"| `{item['code']}` | {item['count']} |")
                lines.append("")
        else:
            lines.extend(
                [
                    "### Phase 0a Live Results",
                    "",
                    "Reference baseline only (no live LLM JSONL provided for Phase 0a).",
                    "",
                ]
            )

        if has_p0b_live:
            p0b_live = live["phase0b"]
            lines.extend(
                [
                    "### Phase 0b Live Results (Per Model & Language)",
                    "",
                    "| Model | Language | Trials | Pass@1 | Final Pass Rate | Mean Repair Turns (Passed) | Mean Repair Turns (Penalized) | Top Diagnostic Codes |",
                    "|---|---|---:|---:|---:|---:|---:|---|",
                ]
            )
            for model in p0b_live["models"]:
                for lang in p0b_live["langs"]:
                    stats = p0b_live["by_model_lang"].get(model, {}).get(lang)
                    if not stats:
                        continue
                    lines.append(
                        f"| `{model}` | `{lang}` | {stats['total_trials']} | "
                        f"{_fmt_pct(stats['pass_at_1'])} | {_fmt_pct(stats['final_pass_rate'])} | "
                        f"{_fmt_float(stats['mean_repair_turns_passed'])} | {_fmt_float(stats['mean_repair_turns_penalized'])} | "
                        f"{_fmt_top_diags(stats['top_diagnostics'])} |"
                    )

            lines.extend(
                [
                    "",
                    "#### Phase 0b Breakdown by Category",
                    "",
                    "| Model | Language | Category | Trials | Pass@1 | Final Pass Rate | Mean Repair Turns (Passed) | Mean Repair Turns (Penalized) |",
                    "|---|---|---|---:|---:|---:|---:|---:|",
                ]
            )
            for model in p0b_live["models"]:
                for lang in p0b_live["langs"]:
                    cat_map = p0b_live["by_model_lang_category"].get(model, {}).get(lang, {})
                    for cat in p0b_live["categories"]:
                        cstats = cat_map.get(cat)
                        if not cstats:
                            continue
                        lines.append(
                            f"| `{model}` | `{lang}` | `{cat}` | {cstats['total_trials']} | "
                            f"{_fmt_pct(cstats['pass_at_1'])} | {_fmt_pct(cstats['final_pass_rate'])} | "
                            f"{_fmt_float(cstats['mean_repair_turns_passed'])} | {_fmt_float(cstats['mean_repair_turns_penalized'])} |"
                        )
            lines.append("")
        else:
            lines.extend(
                [
                    "### Phase 0b Live Results",
                    "",
                    "Reference baseline only (no live LLM JSONL provided for Phase 0b).",
                    "",
                ]
            )

    _render_live_commands(lines)
    return "\n".join(lines).rstrip() + "\n"


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(
        description="Compute Phase 0a/0b static baseline and live LLM evaluation reports."
    )
    ap.add_argument(
        "--repo-root",
        type=Path,
        default=REPO_ROOT,
        help="Repository root path (defaults to current repo).",
    )
    ap.add_argument(
        "--phase0a-jsonl",
        type=Path,
        nargs="+",
        default=None,
        help="Path(s) to Phase 0a trials JSONL generated by tools/phase0a/eval_runner.py.",
    )
    ap.add_argument(
        "--phase0b-jsonl",
        type=Path,
        nargs="+",
        default=None,
        help="Path(s) to Phase 0b trials JSONL generated by tools/phase0b/eval_runner.py.",
    )
    ap.add_argument(
        "--out",
        type=Path,
        default=None,
        help="Output path for rendered Markdown report.",
    )
    ap.add_argument(
        "--json",
        action="store_true",
        default=False,
        help="Print structured JSON summary to stdout.",
    )
    args = ap.parse_args(argv)

    report = build_report_data(
        repo_root=args.repo_root.resolve(),
        phase0a_jsonl=args.phase0a_jsonl,
        phase0b_jsonl=args.phase0b_jsonl,
    )
    markdown = render_markdown_report(report)

    if args.out is not None:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(markdown, encoding="utf-8")

    if args.json:
        print(json.dumps(report, indent=2))
    elif args.out is not None:
        print(f"Wrote benchmark report to {args.out}")
    else:
        print(markdown, end="")

    return 0


if __name__ == "__main__":
    raise SystemExit(main())

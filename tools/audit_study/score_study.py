#!/usr/bin/env python3
"""Verify the §12.3 human audit study kit and score reviewer study submissions."""

from __future__ import annotations

import argparse
from collections import defaultdict
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from typing import Any

if __package__ in (None, ""):
    _repo_root_hint = str(Path(__file__).resolve().parents[2])
    if _repo_root_hint not in sys.path:
        sys.path.insert(0, _repo_root_hint)

REPO_ROOT = Path(__file__).resolve().parents[2]
DEFAULT_STUDY_DIR = REPO_ROOT / "bench" / "audit_study"
DEFAULT_DEFECTS_PATH = DEFAULT_STUDY_DIR / "defects.json"

REQUIRED_MODULE_IDS = (
    "01_uart_driver",
    "02_ledger_service",
    "03_task_scheduler",
    "04_ui_checkout_form",
)
REQUIRED_4Q_KEYS = (
    "alloc",
    "suspends",
    "external_caps",
    "with_bindings",
    "error_variants",
    "has_unsafe",
)
GROUP_ALIASES = {
    "faro_audit": "faro_audit",
    "faro": "faro_audit",
    "control": "control",
    "rust": "control",
    "rust_baseline": "control",
}


def ensure_faro_binary(repo_root: Path) -> Path:
    """Locate `target/debug/faro`, building `faro-cli` via cargo if absent."""
    bin_path = repo_root / "target" / "debug" / "faro"
    if bin_path.is_file() and os.access(bin_path, os.X_OK):
        return bin_path
    env = os.environ.copy()
    env.pop("RUSTFLAGS", None)
    env.pop("CARGO_ENCODED_RUSTFLAGS", None)
    subprocess.run(
        ["cargo", "build", "--locked", "-p", "faro-cli"],
        cwd=repo_root,
        env=env,
        timeout=60,
        check=True,
    )
    if not bin_path.is_file():
        raise FileNotFoundError(f"Expected built binary at {bin_path}")
    return bin_path


def _normalize_modules(defects_spec: dict[str, Any]) -> dict[str, dict[str, Any]]:
    raw = defects_spec.get("modules", [])
    if isinstance(raw, dict):
        out: dict[str, dict[str, Any]] = {}
        for mod_id, mod_val in raw.items():
            entry = dict(mod_val)
            entry.setdefault("id", mod_id)
            out[mod_id] = entry
        return out
    if isinstance(raw, list):
        return {
            str(item["id"]): item
            for item in raw
            if isinstance(item, dict) and "id" in item
        }
    return {}


def _extract_audit_facts(module_audit: dict[str, Any]) -> dict[str, Any]:
    pub_fns = module_audit.get("pub_fns", [])
    priv_fns = module_audit.get("private_fns", [])
    all_fns = list(pub_fns) + list(priv_fns)

    alloc = any(bool(fn.get("alloc")) for fn in all_fns)
    suspends = any(bool(fn.get("suspends")) for fn in all_fns)
    has_unsafe = any(bool(fn.get("has_unsafe")) for fn in all_fns) or bool(
        module_audit.get("unsafe_items")
    )

    external_caps = sorted(
        {c for fn in pub_fns for c in fn.get("expanded_uses", [])}
        | {c for fn in priv_fns for c in fn.get("inferred_uses", [])}
    )

    with_bindings: list[str] = []
    for binding in module_audit.get("cap_bindings", []):
        enclosing = binding.get("enclosing_fn", "")
        cap_name = binding.get("cap_name", "")
        impl_ty = binding.get("impl_ty", "")
        prefix = "inout " if binding.get("is_inout") else ""
        with_bindings.append(f"{enclosing}: {cap_name} -> {prefix}{impl_ty}")

    error_variants = sorted(
        {err for fn in pub_fns for err in fn.get("inferred_errors", [])}
    )

    return {
        "alloc": alloc,
        "suspends": suspends,
        "external_caps": external_caps,
        "with_bindings": with_bindings,
        "error_variants": error_variants,
        "has_unsafe": has_unsafe,
    }


def _validate_defects_schema(defects_spec: dict[str, Any]) -> list[str]:
    errors: list[str] = []
    if defects_spec.get("version") != "audit-study-v1":
        errors.append(
            f"Expected defects.json version 'audit-study-v1', got {defects_spec.get('version')!r}"
        )

    gate = defects_spec.get("gate")
    if not isinstance(gate, dict):
        errors.append("defects.json missing 'gate' object")
    else:
        for key in (
            "min_reviewers",
            "max_time_ratio_vs_control",
            "min_four_question_accuracy",
        ):
            if key not in gate:
                errors.append(f"defects.json gate missing '{key}'")

    modules_map = _normalize_modules(defects_spec)
    if len(modules_map) != len(REQUIRED_MODULE_IDS):
        errors.append(
            f"Expected {len(REQUIRED_MODULE_IDS)} modules in defects.json, found {len(modules_map)}"
        )
    for mod_id in REQUIRED_MODULE_IDS:
        if mod_id not in modules_map:
            errors.append(f"defects.json missing required module '{mod_id}'")

    total_defects = 0
    seen_defect_ids: set[str] = set()
    for mod_id, mod in modules_map.items():
        for key in ("faro_file", "rust_file", "defects", "factual_four_questions"):
            if key not in mod:
                errors.append(f"Module '{mod_id}' missing key '{key}'")

        defects = mod.get("defects", [])
        if not isinstance(defects, list) or not (2 <= len(defects) <= 3):
            count = len(defects) if isinstance(defects, list) else type(defects).__name__
            errors.append(f"Module '{mod_id}' must have 2-3 defects, found {count}")
        else:
            total_defects += len(defects)
            for idx, defect in enumerate(defects):
                if not isinstance(defect, dict):
                    errors.append(f"Module '{mod_id}' defect #{idx} must be an object")
                    continue
                for dkey in ("id", "kind", "function", "description", "visible_in_audit"):
                    if dkey not in defect:
                        errors.append(
                            f"Module '{mod_id}' defect {defect.get('id', idx)} missing '{dkey}'"
                        )
                did = defect.get("id")
                if isinstance(did, str):
                    if did in seen_defect_ids:
                        errors.append(f"Duplicate defect id '{did}'")
                    seen_defect_ids.add(did)

        fq = mod.get("factual_four_questions", {})
        if not isinstance(fq, dict):
            errors.append(f"Module '{mod_id}' factual_four_questions must be an object")
        else:
            for fkey in REQUIRED_4Q_KEYS:
                if fkey not in fq:
                    errors.append(
                        f"Module '{mod_id}' factual_four_questions missing '{fkey}'"
                    )

    if total_defects < 10:
        errors.append(f"Expected >= 10 total planted defects, found {total_defects}")

    return errors


def verify_kit(repo_root: Path) -> list[str]:
    """Validate defects.json, compile/audit all 4 Faro modules, and compile all 4 Rust baselines."""
    study_dir = repo_root / "bench" / "audit_study"
    defects_path = study_dir / "defects.json"
    if not defects_path.is_file():
        return [f"Missing defects specification: {defects_path}"]

    try:
        defects_spec = json.loads(defects_path.read_text(encoding="utf-8"))
    except json.JSONDecodeError as exc:
        return [f"Invalid JSON in {defects_path}: {exc}"]

    errors = _validate_defects_schema(defects_spec)
    modules_map = _normalize_modules(defects_spec)

    try:
        faro_bin = ensure_faro_binary(repo_root)
    except Exception as exc:
        errors.append(f"Failed to locate/build faro binary: {exc}")
        return errors

    with tempfile.TemporaryDirectory() as tmp_dir:
        tmp_path = Path(tmp_dir)
        for mod_id, mod in modules_map.items():
            faro_rel = mod.get("faro_file")
            rust_rel = mod.get("rust_file")

            if isinstance(faro_rel, str):
                faro_path = study_dir / faro_rel
                if not faro_path.is_file():
                    errors.append(f"Module '{mod_id}' missing faro_file: {faro_path}")
                else:
                    try:
                        check_proc = subprocess.run(
                            [str(faro_bin), "check", "--json", str(faro_path)],
                            capture_output=True,
                            text=True,
                            timeout=60,
                        )
                    except subprocess.TimeoutExpired:
                        errors.append(f"faro check timed out for {mod_id}")
                        check_proc = None

                    if check_proc is not None:
                        if check_proc.returncode != 0:
                            errors.append(
                                f"faro check failed for {mod_id} (exit {check_proc.returncode}): "
                                f"{check_proc.stdout.strip() or check_proc.stderr.strip()}"
                            )
                        else:
                            try:
                                check_json = json.loads(check_proc.stdout)
                                if not check_json.get("ok") or check_json.get("diagnostics"):
                                    errors.append(
                                        f"faro check reported diagnostics for {mod_id}: {check_json}"
                                    )
                            except json.JSONDecodeError as exc:
                                errors.append(
                                    f"Invalid faro check --json output for {mod_id}: {exc}"
                                )

                    try:
                        audit_proc = subprocess.run(
                            [str(faro_bin), "audit", "--json", str(faro_path)],
                            capture_output=True,
                            text=True,
                            timeout=60,
                        )
                    except subprocess.TimeoutExpired:
                        errors.append(f"faro audit timed out for {mod_id}")
                        audit_proc = None

                    if audit_proc is not None:
                        if audit_proc.returncode != 0:
                            errors.append(
                                f"faro audit failed for {mod_id} (exit {audit_proc.returncode}): "
                                f"{audit_proc.stdout.strip() or audit_proc.stderr.strip()}"
                            )
                        else:
                            try:
                                audit_json = json.loads(audit_proc.stdout)
                                if not audit_json.get("ok") or not audit_json.get("modules"):
                                    errors.append(
                                        f"faro audit returned ok=false or empty modules for {mod_id}"
                                    )
                                else:
                                    actual = _extract_audit_facts(audit_json["modules"][0])
                                    gt = mod.get("factual_four_questions", {})
                                    for bool_key in ("alloc", "suspends", "has_unsafe"):
                                        if bool_key in gt and bool(gt[bool_key]) != actual[bool_key]:
                                            errors.append(
                                                f"{mod_id}: defects.json {bool_key}={gt[bool_key]} "
                                                f"does not match faro audit {actual[bool_key]}"
                                            )
                                    for list_key in (
                                        "external_caps",
                                        "with_bindings",
                                        "error_variants",
                                    ):
                                        if list_key in gt and set(gt[list_key]) != set(actual[list_key]):
                                            errors.append(
                                                f"{mod_id}: defects.json {list_key}={gt[list_key]} "
                                                f"does not match faro audit {actual[list_key]}"
                                            )
                            except json.JSONDecodeError as exc:
                                errors.append(
                                    f"Invalid faro audit --json output for {mod_id}: {exc}"
                                )

            if isinstance(rust_rel, str):
                rust_path = study_dir / rust_rel
                if not rust_path.is_file():
                    errors.append(f"Module '{mod_id}' missing rust_file: {rust_path}")
                else:
                    rlib_out = tmp_path / f"lib{mod_id}.rlib"
                    try:
                        rust_proc = subprocess.run(
                            [
                                "rustc",
                                "--edition",
                                "2021",
                                "--crate-type",
                                "lib",
                                "-D",
                                "warnings",
                                str(rust_path),
                                "-o",
                                str(rlib_out),
                            ],
                            capture_output=True,
                            text=True,
                            timeout=60,
                        )
                        if rust_proc.returncode != 0:
                            errors.append(
                                f"rustc failed for {mod_id} (exit {rust_proc.returncode}): "
                                f"{rust_proc.stderr.strip()}"
                            )
                    except FileNotFoundError:
                        errors.append("rustc compiler not found on PATH")
                    except subprocess.TimeoutExpired:
                        errors.append(f"rustc timed out for {mod_id}")

    return errors


def _normalize_binding_str(item: Any) -> str:
    if isinstance(item, str):
        return " ".join(item.split())
    if isinstance(item, dict):
        enclosing = item.get("enclosing_fn", "")
        cap_name = item.get("cap_name", "")
        impl_ty = item.get("impl_ty", "")
        prefix = "inout " if item.get("is_inout") else ""
        return " ".join(f"{enclosing}: {cap_name} -> {prefix}{impl_ty}".split())
    return str(item)


def _score_four_questions(
    response: Any,
    ground_truth: dict[str, Any],
    elapsed_seconds: float | None = None,
) -> tuple[int, int]:
    """Return (correct_count, total_count=4) for a 60-second Q1-Q4 response."""
    if elapsed_seconds is not None and elapsed_seconds > 60.0:
        return 0, 4

    if isinstance(response, list):
        flags = [bool(x) for x in response[:4]]
        while len(flags) < 4:
            flags.append(False)
        return sum(1 for f in flags if f), 4

    if not isinstance(response, dict):
        return 0, 4

    if all(k in response for k in ("q1_correct", "q2_correct", "q3_correct", "q4_correct")):
        flags = [
            bool(response["q1_correct"]),
            bool(response["q2_correct"]),
            bool(response["q3_correct"]),
            bool(response["q4_correct"]),
        ]
        return sum(1 for f in flags if f), 4

    # Q1: alloc + suspends
    q1_ok = (
        "alloc" in response
        and "suspends" in response
        and bool(response["alloc"]) == bool(ground_truth["alloc"])
        and bool(response["suspends"]) == bool(ground_truth["suspends"])
    )

    # Q2: external_caps + with_bindings
    gt_caps = set(ground_truth.get("external_caps", []))
    raw_caps = response.get("external_caps")
    ans_caps = (
        set(raw_caps)
        if isinstance(raw_caps, list) and all(isinstance(x, str) for x in raw_caps)
        else None
    )
    gt_with = {_normalize_binding_str(x) for x in ground_truth.get("with_bindings", [])}
    if "with_bindings" in response:
        raw_with = response.get("with_bindings")
        ans_with = (
            {_normalize_binding_str(x) for x in raw_with}
            if isinstance(raw_with, list)
            else None
        )
    else:
        ans_with = set() if not gt_with else None
    q2_ok = ans_caps is not None and ans_caps == gt_caps and ans_with == gt_with

    # Q3: error_variants
    gt_errs = set(ground_truth.get("error_variants", []))
    raw_errs = response.get("error_variants")
    ans_errs = (
        set(raw_errs)
        if isinstance(raw_errs, list) and all(isinstance(x, str) for x in raw_errs)
        else None
    )
    q3_ok = ans_errs is not None and ans_errs == gt_errs

    # Q4: has_unsafe
    q4_ok = "has_unsafe" in response and bool(response["has_unsafe"]) == bool(
        ground_truth["has_unsafe"]
    )

    return sum(1 for ok in (q1_ok, q2_ok, q3_ok, q4_ok) if ok), 4


def _expand_submission(
    sub: dict[str, Any],
    idx: int,
    modules_map: dict[str, dict[str, Any]],
) -> list[dict[str, Any]]:
    raw_group = str(sub.get("group", "")).strip().lower()
    group = GROUP_ALIASES.get(raw_group)
    if group is None:
        raise ValueError(f"Submission #{idx} has invalid group {sub.get('group')!r}")

    reviewer_id = str(sub.get("reviewer_id") or f"_anon_{idx}")

    nested_modules = sub.get("modules")
    if isinstance(nested_modules, dict):
        items: list[dict[str, Any]] = []
        per_mod_secs = (
            float(sub["review_seconds"]) / len(nested_modules)
            if sub.get("review_seconds") is not None and nested_modules
            else None
        )
        for mod_id, mod_entry in nested_modules.items():
            items.append(
                {
                    "reviewer_id": reviewer_id,
                    "group": group,
                    "module_id": mod_id,
                    "detected_defects": mod_entry.get(
                        "detected_defects", mod_entry.get("found_defects", [])
                    ),
                    "review_seconds": mod_entry.get("review_seconds", per_mod_secs),
                    "four_questions": mod_entry.get("four_questions"),
                    "four_question_seconds": mod_entry.get("four_question_seconds"),
                }
            )
        return items

    if isinstance(nested_modules, list):
        items = []
        per_mod_secs = (
            float(sub["review_seconds"]) / len(nested_modules)
            if sub.get("review_seconds") is not None and nested_modules
            else None
        )
        for mod_entry in nested_modules:
            items.append(
                {
                    "reviewer_id": reviewer_id,
                    "group": group,
                    "module_id": mod_entry.get("module_id", mod_entry.get("id")),
                    "detected_defects": mod_entry.get(
                        "detected_defects", mod_entry.get("found_defects", [])
                    ),
                    "review_seconds": mod_entry.get("review_seconds", per_mod_secs),
                    "four_questions": mod_entry.get("four_questions"),
                    "four_question_seconds": mod_entry.get("four_question_seconds"),
                }
            )
        return items

    # Whole-study dict with per-module four_questions map and no module_id
    fq = sub.get("four_questions")
    if not sub.get("module_id") and isinstance(fq, dict) and any(k in modules_map for k in fq):
        detected_set = set(sub.get("detected_defects", sub.get("found_defects", [])))
        mod_ids = list(modules_map.keys())
        per_mod_secs = (
            float(sub["review_seconds"]) / len(mod_ids)
            if sub.get("review_seconds") is not None and mod_ids
            else None
        )
        items = []
        for mod_id in mod_ids:
            mod_def_ids = {d["id"] for d in modules_map[mod_id].get("defects", [])}
            items.append(
                {
                    "reviewer_id": reviewer_id,
                    "group": group,
                    "module_id": mod_id,
                    "detected_defects": sorted(detected_set & mod_def_ids),
                    "review_seconds": per_mod_secs,
                    "four_questions": fq.get(mod_id),
                    "four_question_seconds": sub.get("four_question_seconds"),
                }
            )
        return items

    return [
        {
            "reviewer_id": reviewer_id,
            "group": group,
            "module_id": sub.get("module_id"),
            "detected_defects": sub.get("detected_defects", sub.get("found_defects", [])),
            "review_seconds": sub.get("review_seconds"),
            "four_questions": fq,
            "four_question_seconds": sub.get("four_question_seconds"),
        }
    ]


def _summarize_group(
    entries: list[dict[str, Any]],
    modules_map: dict[str, dict[str, Any]],
) -> dict[str, Any]:
    if not entries:
        return {
            "reviewer_count": 0,
            "submission_count": 0,
            "mean_defect_detection_rate": None,
            "mean_review_seconds": None,
            "four_question_accuracy": None,
            "four_question_correct": 0,
            "four_question_total": 0,
            "_reviewer_ids": set(),
        }

    all_defect_ids = {
        d["id"] for mod in modules_map.values() for d in mod.get("defects", [])
    }

    by_reviewer: dict[str, list[dict[str, Any]]] = defaultdict(list)
    for entry in entries:
        by_reviewer[entry["reviewer_id"]].append(entry)

    reviewer_detection_rates: list[float] = []
    reviewer_mean_seconds: list[float] = []
    fq_correct_total = 0
    fq_count_total = 0

    for rev_entries in by_reviewer.values():
        detected_total = 0
        possible_total = 0
        seen_module_ids: set[str] = set()
        seen_whole_study = False
        rev_seconds: list[float] = []

        for entry in rev_entries:
            mod_id = entry.get("module_id")
            detected = set(entry.get("detected_defects") or [])
            if mod_id is not None:
                if mod_id not in modules_map:
                    raise ValueError(f"Unknown module_id: {mod_id!r}")
                if mod_id in seen_module_ids:
                    continue
                seen_module_ids.add(mod_id)
                mod_defects = {d["id"] for d in modules_map[mod_id].get("defects", [])}
                detected_total += len(detected & mod_defects)
                possible_total += len(mod_defects)

                fq_resp = entry.get("four_questions")
                if fq_resp is not None:
                    gt = modules_map[mod_id].get("factual_four_questions", {})
                    elapsed_4q = entry.get("four_question_seconds")
                    c, t = _score_four_questions(
                        fq_resp,
                        gt,
                        float(elapsed_4q) if elapsed_4q is not None else None,
                    )
                    fq_correct_total += c
                    fq_count_total += t
            else:
                if seen_whole_study:
                    continue
                seen_whole_study = True
                detected_total += len(detected & all_defect_ids)
                possible_total += len(all_defect_ids)

            if entry.get("review_seconds") is not None:
                rev_seconds.append(float(entry["review_seconds"]))

        if possible_total > 0:
            reviewer_detection_rates.append(detected_total / possible_total)
        if rev_seconds:
            reviewer_mean_seconds.append(sum(rev_seconds) / len(rev_seconds))

    mean_det = (
        sum(reviewer_detection_rates) / len(reviewer_detection_rates)
        if reviewer_detection_rates
        else None
    )
    mean_secs = (
        sum(reviewer_mean_seconds) / len(reviewer_mean_seconds)
        if reviewer_mean_seconds
        else None
    )
    fq_acc = (fq_correct_total / fq_count_total) if fq_count_total > 0 else None

    return {
        "reviewer_count": len(by_reviewer),
        "submission_count": len(entries),
        "mean_defect_detection_rate": mean_det,
        "mean_review_seconds": mean_secs,
        "four_question_accuracy": fq_acc,
        "four_question_correct": fq_correct_total,
        "four_question_total": fq_count_total,
        "_reviewer_ids": set(by_reviewer.keys()),
    }


def score_study(submissions: list[dict[str, Any]], defects_spec: dict[str, Any]) -> dict[str, Any]:
    """Score §12.3 human audit study submissions against planted defect ground truth."""
    modules_map = _normalize_modules(defects_spec)
    gate_cfg = defects_spec.get("gate", {})
    min_reviewers = int(gate_cfg.get("min_reviewers", 6))
    max_time_ratio = float(gate_cfg.get("max_time_ratio_vs_control", 0.50))
    min_4q_acc = float(gate_cfg.get("min_four_question_accuracy", 0.95))

    faro_entries: list[dict[str, Any]] = []
    control_entries: list[dict[str, Any]] = []
    for idx, sub in enumerate(submissions):
        for item in _expand_submission(sub, idx, modules_map):
            if item["group"] == "faro_audit":
                faro_entries.append(item)
            else:
                control_entries.append(item)

    faro_summary = _summarize_group(faro_entries, modules_map)
    control_summary = _summarize_group(control_entries, modules_map)

    all_reviewer_ids = faro_summary.pop("_reviewer_ids") | control_summary.pop("_reviewer_ids")
    total_reviewers = len(all_reviewer_ids)

    faro_secs = faro_summary["mean_review_seconds"]
    ctrl_secs = control_summary["mean_review_seconds"]
    time_ratio: float | None = None
    if faro_secs is not None and ctrl_secs is not None and ctrl_secs > 0:
        time_ratio = faro_secs / ctrl_secs

    reasons: list[str] = []
    complete = True
    if faro_summary["reviewer_count"] == 0:
        complete = False
        reasons.append("Missing reviewers in faro_audit group")
    if control_summary["reviewer_count"] == 0:
        complete = False
        reasons.append("Missing reviewers in control group")
    if total_reviewers < min_reviewers:
        complete = False
        reasons.append(
            f"Total reviewers {total_reviewers} is below required minimum {min_reviewers}"
        )

    faro_det = faro_summary["mean_defect_detection_rate"]
    ctrl_det = control_summary["mean_defect_detection_rate"]
    faro_4q = faro_summary["four_question_accuracy"]

    detection_passed: bool | None = (
        (faro_det + 1e-12 >= ctrl_det)
        if faro_det is not None and ctrl_det is not None
        else None
    )
    time_passed: bool | None = (
        (time_ratio <= max_time_ratio + 1e-12)
        if time_ratio is not None
        else None
    )
    four_q_passed: bool | None = (
        (faro_4q + 1e-12 >= min_4q_acc)
        if faro_4q is not None
        else None
    )

    if not complete:
        verdict = "INCOMPLETE"
    else:
        missing_metrics = False
        if detection_passed is None:
            missing_metrics = True
            reasons.append("Missing defect detection measurements for faro_audit or control")
        elif not detection_passed:
            reasons.append(
                f"faro_audit detection rate ({faro_det}) < control detection rate ({ctrl_det})"
            )
        if time_passed is None:
            missing_metrics = True
            reasons.append("Missing review_seconds timing measurements for time_ratio_vs_control")
        elif not time_passed:
            reasons.append(
                f"time_ratio_vs_control ({time_ratio}) exceeds max {max_time_ratio:.2f}"
            )
        if four_q_passed is None:
            missing_metrics = True
            reasons.append("Missing four_questions responses for faro_audit")
        elif not four_q_passed:
            reasons.append(
                f"four_question_accuracy ({faro_4q}) is below min {min_4q_acc:.2f}"
            )

        if missing_metrics:
            verdict = "INCOMPLETE"
        elif reasons:
            verdict = "FAIL"
        else:
            verdict = "PASS"

    return {
        "version": defects_spec.get("version", "audit-study-v1"),
        "verdict": verdict,
        "reasons": reasons,
        "total_reviewers": total_reviewers,
        "faro_audit": faro_summary,
        "control": control_summary,
        "time_ratio_vs_control": time_ratio,
        "gates": {
            "min_reviewers": {
                "threshold": min_reviewers,
                "actual": total_reviewers,
                "passed": complete,
            },
            "defect_detection": {
                "faro_audit": faro_det,
                "control": ctrl_det,
                "passed": detection_passed if complete else None,
            },
            "time_ratio_vs_control": {
                "threshold": max_time_ratio,
                "actual": time_ratio,
                "passed": time_passed if complete else None,
            },
            "four_question_accuracy": {
                "threshold": min_4q_acc,
                "actual": faro_4q,
                "passed": four_q_passed if complete else None,
            },
        },
    }


def _fmt_pct(val: float | None) -> str:
    if val is None:
        return "n/a"
    return f"{val * 100:.1f}%"


def _fmt_secs(val: float | None) -> str:
    if val is None:
        return "n/a"
    return f"{val:.1f}s"


def render_markdown(report: dict[str, Any]) -> str:
    """Render a §12.3 study report dict into concise Markdown."""
    faro = report["faro_audit"]
    ctrl = report["control"]
    gates = report["gates"]

    lines = [
        "# Faro §12.3 Human Audit Study Report",
        "",
        f"**Verdict:** `{report['verdict']}`",
        f"**Total Reviewers:** {report['total_reviewers']}",
        "",
        "## Group Comparison",
        "",
        "| Metric | `faro_audit` | `control` |",
        "|---|---:|---:|",
        f"| Reviewers | {faro['reviewer_count']} | {ctrl['reviewer_count']} |",
        f"| Submissions | {faro['submission_count']} | {ctrl['submission_count']} |",
        f"| Mean Defect Detection Rate | {_fmt_pct(faro['mean_defect_detection_rate'])} | {_fmt_pct(ctrl['mean_defect_detection_rate'])} |",
        f"| Mean Review Time | {_fmt_secs(faro['mean_review_seconds'])} | {_fmt_secs(ctrl['mean_review_seconds'])} |",
        f"| 4-Question 60s Accuracy | {_fmt_pct(faro['four_question_accuracy'])} | {_fmt_pct(ctrl['four_question_accuracy'])} |",
        "",
        "## §12.3 Gate Evaluation",
        "",
        "| Gate | Requirement | Actual | Status |",
        "|---|---|---|---|",
    ]

    def _status_label(flag: bool | None) -> str:
        if flag is None:
            return "INCOMPLETE"
        return "PASS" if flag else "FAIL"

    mr = gates["min_reviewers"]
    lines.append(
        f"| Reviewer Count | >= {mr['threshold']} (both groups non-empty) | {mr['actual']} | {_status_label(mr['passed'])} |"
    )
    dd = gates["defect_detection"]
    lines.append(
        f"| Defect Detection | faro_audit >= control | {_fmt_pct(dd['faro_audit'])} vs {_fmt_pct(dd['control'])} | {_status_label(dd['passed'])} |"
    )
    tr = gates["time_ratio_vs_control"]
    tr_str = f"{tr['actual']:.3f} ({_fmt_pct(tr['actual'])})" if tr["actual"] is not None else "n/a"
    lines.append(
        f"| Review Time Ratio | <= {tr['threshold']:.2f} | {tr_str} | {_status_label(tr['passed'])} |"
    )
    fq = gates["four_question_accuracy"]
    lines.append(
        f"| 4-Question 60s Accuracy | >= {_fmt_pct(fq['threshold'])} | {_fmt_pct(fq['actual'])} | {_status_label(fq['passed'])} |"
    )

    if report["reasons"]:
        lines.extend(["", "## Reasons", ""])
        for reason in report["reasons"]:
            lines.append(f"- {reason}")

    lines.append("")
    return "\n".join(lines)


def _load_submissions(path: Path) -> list[dict[str, Any]]:
    text = path.read_text(encoding="utf-8").strip()
    if not text:
        return []
    if text.startswith("["):
        data = json.loads(text)
        if not isinstance(data, list):
            raise ValueError(f"Expected JSON array in {path}")
        return data
    return [json.loads(line) for line in text.splitlines() if line.strip()]


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(
        description="Verify the §12.3 human audit study kit or score reviewer submissions."
    )
    ap.add_argument(
        "--verify-kit",
        action="store_true",
        help="Validate defects.json, compile/audit all 4 Faro modules, and compile all 4 Rust baselines.",
    )
    ap.add_argument(
        "--repo-root",
        type=Path,
        default=REPO_ROOT,
        help="Repository root directory.",
    )
    ap.add_argument(
        "--defects",
        type=Path,
        default=DEFAULT_DEFECTS_PATH,
        help="Path to defects.json ground truth.",
    )
    ap.add_argument(
        "--submissions",
        type=Path,
        default=None,
        help="Path to reviewer submissions JSONL (or JSON array).",
    )
    ap.add_argument("--out-md", type=Path, default=None)
    ap.add_argument("--out-json", type=Path, default=None)
    args = ap.parse_args(argv)

    if not args.verify_kit and args.submissions is None:
        ap.error("Specify --verify-kit and/or --submissions <path>")

    if args.verify_kit:
        errors = verify_kit(args.repo_root)
        if errors:
            for err in errors:
                print(f"ERROR: {err}", file=sys.stderr)
            return 1
        print("verify_kit: OK (4 Faro modules checked & audited, 4 Rust baselines compiled, defects.json verified)")

    if args.submissions is not None:
        defects_spec = json.loads(args.defects.read_text(encoding="utf-8"))
        submissions = _load_submissions(args.submissions)
        report = score_study(submissions, defects_spec)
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

"""Phase 0b LLM evaluation runner with multi-round JSON feedback repair loop."""

from __future__ import annotations

import argparse
from datetime import datetime, timezone
import json
from pathlib import Path
import re
import sys
from typing import Any, Callable

if __package__ and __package__.startswith("tools."):
    from tools.check_primer_budget import estimate_tokens
    from tools.phase0a.eval_runner import (
        AnthropicProvider,
        GeminiProvider,
        MockProvider,
        OpenAICompatProvider,
        Provider,
        build_system_prompt,
        extract_code_block,
    )
    from tools.phase0b.checker import (
        Phase0bCheckOutcome,
        check_faro_phase0b,
        check_rust_phase0b,
        check_zig_phase0b,
        ensure_faro_binary,
    )
else:
    _tools_dir = str(Path(__file__).resolve().parents[1])
    if _tools_dir not in sys.path:
        sys.path.insert(0, _tools_dir)
    from check_primer_budget import estimate_tokens
    from phase0a.eval_runner import (
        AnthropicProvider,
        GeminiProvider,
        MockProvider,
        OpenAICompatProvider,
        Provider,
        build_system_prompt,
        extract_code_block,
    )
    from phase0b.checker import (
        Phase0bCheckOutcome,
        check_faro_phase0b,
        check_rust_phase0b,
        check_zig_phase0b,
        ensure_faro_binary,
    )

REPO_ROOT = Path(__file__).resolve().parents[2]
DEFAULT_PHASE0B_DIR = REPO_ROOT / "bench" / "phase0b"
DEFAULT_MANIFEST_PATH = DEFAULT_PHASE0B_DIR / "manifest.json"

_SECTION_HEADING_RE = re.compile(r"^##\s+(.+?)\s*$", re.MULTILINE)


class Phase0bReferenceProvider(Provider):
    """Offline deterministic provider returning gold reference solutions for Phase 0b."""

    def __init__(
        self,
        phase0b_dir: Path | None = None,
        manifest: dict | None = None,
    ):
        self.phase0b_dir = phase0b_dir or DEFAULT_PHASE0B_DIR
        if manifest is None:
            manifest = json.loads(
                (self.phase0b_dir / "manifest.json").read_text(encoding="utf-8")
            )
        self.manifest = manifest
        self._problems = list(manifest.get("problems", []))
        self._prompt_cache: dict[str, str] = {}
        for prob in self._problems:
            p_path = self.phase0b_dir / prob["prompt_file"]
            if p_path.is_file():
                self._prompt_cache[prob["id"]] = p_path.read_text(encoding="utf-8")

    @staticmethod
    def _infer_lang(system_prompt: str, first_user_msg: str) -> str:
        if "Target language: zig" in first_user_msg:
            return "zig"
        if "Target language: rust" in first_user_msg:
            return "rust"
        if "Target language: faro" in first_user_msg or "## Faro API Contract" in first_user_msg:
            return "faro"
        if "Rust Phase 0a Baseline Primer" in system_prompt or "standalone Rust 2021" in system_prompt:
            return "rust"
        return "faro"

    def _match_problem(self, first_user_msg: str) -> dict:
        for prob in self._problems:
            if prob["id"] in first_user_msg:
                return prob
        for prob in self._problems:
            short_id = prob["id"].split("_", 1)[0]
            if f"# Problem {short_id}:" in first_user_msg:
                return prob
        for prob in self._problems:
            if prob.get("title") and prob["title"] in first_user_msg:
                return prob
        for prob in self._problems:
            cached = self._prompt_cache.get(prob["id"], "")
            if cached and cached.strip() in first_user_msg:
                return prob
        raise KeyError("Phase0bReferenceProvider could not identify problem from prompt text")

    def generate(
        self,
        system_prompt: str,
        messages: list[dict[str, str]],
        model: str,
    ) -> str:
        first_msg = messages[0]["content"] if messages else ""
        prob = self._match_problem(first_msg)
        lang = self._infer_lang(system_prompt, first_msg)
        ref_key = f"{lang}_reference"
        ref_rel = prob.get(ref_key)
        if not ref_rel:
            raise KeyError(f"No {ref_key} configured for problem {prob['id']}")
        source = (self.phase0b_dir / ref_rel).read_text(encoding="utf-8").strip()
        return f"```{lang}\n{source}\n```"


def _build_system_prompt_for_lang(repo_root: Path, lang: str) -> str:
    if lang == "faro":
        return build_system_prompt(repo_root, "faro")
    if lang == "rust":
        return (
            "You are implementing a standalone Rust 2021 baseline solution using only the Rust standard library (no external crates).\n"
            "Use `unsafe` only where bare-metal MMIO requires it.\n\n"
            "## Output Format\n"
            "Return the complete solution inside a single ```rust code block matching the baseline contract."
        )
    if lang == "zig":
        return (
            "You are implementing a Zig baseline solution.\n\n"
            "## Output Format\n"
            "Return the complete solution inside a single ```zig code block matching the baseline contract."
        )
    raise ValueError(f"Unsupported language: {lang!r}")


def _strip_other_lang_notes(prompt_md: str, lang: str) -> str:
    drop_heading = "Rust / Zig Baseline Notes" if lang == "faro" else "Faro API Contract"
    matches = list(_SECTION_HEADING_RE.finditer(prompt_md))
    for idx, match in enumerate(matches):
        if match.group(1).strip() == drop_heading:
            start = match.start()
            end = matches[idx + 1].start() if idx + 1 < len(matches) else len(prompt_md)
            return (prompt_md[:start].rstrip() + "\n\n" + prompt_md[end:].lstrip()).strip()
    return prompt_md.strip()


def build_phase0b_problem_prompt(problem: dict, phase0b_dir: Path, lang: str) -> str:
    """Build the initial user prompt for a Phase 0b problem in the target language."""
    raw_prompt = (phase0b_dir / problem["prompt_file"]).read_text(encoding="utf-8")
    focused = _strip_other_lang_notes(raw_prompt, lang)
    lang_label = {"faro": "Faro", "rust": "Rust", "zig": "Zig"}.get(lang, lang)
    return (
        f"{focused}\n\n"
        f"Target language: {lang}\n"
        f"Problem ID: {problem['id']}\n"
        f"Implement the complete {lang_label} solution in a single ```{lang} code block."
    )


def _summarize_phase0b_round(round_idx: int, outcome: Phase0bCheckOutcome) -> dict[str, Any]:
    error_codes: list[str] = []
    for diag in outcome.diagnostics:
        if not isinstance(diag, dict):
            continue
        code = diag.get("code")
        if isinstance(code, str) and code:
            error_codes.append(code)

    return {
        "round": round_idx,
        "elapsed_ms": outcome.elapsed_ms,
        "ok": outcome.ok,
        "tests_passed": outcome.tests_passed,
        "tests_failed": outcome.tests_failed,
        "error_codes": error_codes,
        "kill_rate_pct": outcome.kill_rate_pct,
    }


def _build_phase0b_repair_feedback(outcome: Phase0bCheckOutcome, lang: str) -> str:
    feedback = outcome.raw_feedback.strip() or "Compilation, test, or contract verification failed."
    return (
        "Your previous submission failed verification with the following JSON diagnostics/test results:\n\n"
        f"{feedback}\n\n"
        f"Fix all errors and return the complete corrected solution in a single ```{lang} code block."
    )


def run_phase0b_trial(
    problem: dict,
    lang: str,
    model: str,
    sample_idx: int,
    provider: Provider,
    checker_fn: Callable[[str, dict], Phase0bCheckOutcome],
    system_prompt: str,
    prompt_text: str,
    max_rounds: int = 3,
) -> dict[str, Any]:
    """Run round 0 generation plus up to `max_rounds` JSON-feedback repair rounds."""
    messages: list[dict[str, str]] = [{"role": "user", "content": prompt_text}]
    rounds: list[dict[str, Any]] = []
    passed = False
    passed_round: int | None = None
    contract_kill_rate_pct: float | None = None

    estimated_tokens = estimate_tokens(system_prompt) + estimate_tokens(prompt_text)

    for round_idx in range(max_rounds + 1):
        raw_response = provider.generate(system_prompt, messages, model)
        estimated_tokens += estimate_tokens(raw_response)

        code = extract_code_block(raw_response, lang)
        outcome = checker_fn(code, problem)
        rounds.append(_summarize_phase0b_round(round_idx, outcome))
        contract_kill_rate_pct = outcome.kill_rate_pct

        if outcome.ok:
            passed = True
            passed_round = round_idx
            break

        if round_idx < max_rounds:
            repair_feedback = _build_phase0b_repair_feedback(outcome, lang)
            estimated_tokens += estimate_tokens(repair_feedback)
            messages.append({"role": "assistant", "content": raw_response})
            messages.append({"role": "user", "content": repair_feedback})

    repair_rounds = passed_round if passed else None
    penalized_repair_rounds = repair_rounds if repair_rounds is not None else max_rounds + 1

    return {
        "problem_id": problem["id"],
        "category": problem["category"],
        "core_contract": bool(problem.get("core_contract", False)),
        "third_party_holdout": bool(problem.get("third_party_holdout", False)),
        "lang": lang,
        "model": model,
        "sample_idx": sample_idx,
        "max_rounds": max_rounds,
        "passed": passed,
        "passed_round": passed_round,
        "repair_rounds": repair_rounds,
        "penalized_repair_rounds": penalized_repair_rounds,
        "estimated_tokens": estimated_tokens,
        "contract_kill_rate_pct": contract_kill_rate_pct,
        "rounds": rounds,
    }


def _create_provider(provider_name: str, phase0b_dir: Path, manifest: dict) -> Provider:
    if provider_name == "reference":
        return Phase0bReferenceProvider(phase0b_dir=phase0b_dir, manifest=manifest)
    if provider_name == "openai":
        return OpenAICompatProvider()
    if provider_name == "anthropic":
        return AnthropicProvider()
    if provider_name == "gemini":
        return GeminiProvider()
    raise ValueError(f"Unknown provider: {provider_name!r}")


def _split_csv_args(values: list[str] | None) -> list[str]:
    if not values:
        return []
    out: list[str] = []
    for item in values:
        for part in item.split(","):
            part = part.strip()
            if part:
                out.append(part)
    return out


def run_eval(
    *,
    provider_name: str = "reference",
    provider: Provider | None = None,
    models: list[str] | None = None,
    langs: list[str] | None = None,
    categories: list[str] | None = None,
    problem_ids: list[str] | None = None,
    samples: int = 5,
    max_rounds: int = 3,
    repo_root: Path = REPO_ROOT,
    manifest_path: Path = DEFAULT_MANIFEST_PATH,
    out_path: Path | None = None,
) -> list[dict[str, Any]]:
    """Run Phase 0b evaluation trials across selected problems, languages, and models."""
    phase0b_dir = manifest_path.parent
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))

    active_provider = provider or _create_provider(provider_name, phase0b_dir, manifest)
    active_langs = langs or ["faro"]
    active_models = models or (["reference"] if provider_name == "reference" else [])
    if not active_models:
        raise ValueError("--models is required for non-reference providers")

    problems = list(manifest.get("problems", []))
    if categories:
        cat_set = set(categories)
        problems = [p for p in problems if p["category"] in cat_set]
    if problem_ids:
        id_set = set(problem_ids)
        problems = [p for p in problems if p["id"] in id_set]

    checkers: dict[str, Callable[[str, dict], Phase0bCheckOutcome]] = {}
    system_prompts: dict[str, str] = {}

    if "faro" in active_langs:
        faro_bin = ensure_faro_binary(repo_root)
        checkers["faro"] = (
            lambda src, prob, rr=repo_root, fb=faro_bin: check_faro_phase0b(src, prob, rr, fb)
        )
        system_prompts["faro"] = _build_system_prompt_for_lang(repo_root, "faro")

    if "rust" in active_langs:
        checkers["rust"] = lambda src, prob, rr=repo_root: check_rust_phase0b(src, prob, rr)
        system_prompts["rust"] = _build_system_prompt_for_lang(repo_root, "rust")

    if "zig" in active_langs:
        checkers["zig"] = lambda src, prob, rr=repo_root: check_zig_phase0b(src, prob, rr)
        system_prompts["zig"] = _build_system_prompt_for_lang(repo_root, "zig")

    trials: list[dict[str, Any]] = []
    if out_path is not None:
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_file = out_path.open("w", encoding="utf-8")
    else:
        out_file = None

    try:
        for lang in active_langs:
            checker_fn = checkers[lang]
            sys_prompt = system_prompts[lang]
            for model in active_models:
                for prob in problems:
                    prompt_text = build_phase0b_problem_prompt(prob, phase0b_dir, lang)
                    for sample_idx in range(samples):
                        trial = run_phase0b_trial(
                            problem=prob,
                            lang=lang,
                            model=model,
                            sample_idx=sample_idx,
                            provider=active_provider,
                            checker_fn=checker_fn,
                            system_prompt=sys_prompt,
                            prompt_text=prompt_text,
                            max_rounds=max_rounds,
                        )
                        trials.append(trial)
                        if out_file is not None:
                            out_file.write(json.dumps(trial) + "\n")
                            out_file.flush()
    finally:
        if out_file is not None:
            out_file.close()

    return trials


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="Run Phase 0b benchmark evaluation.")
    ap.add_argument(
        "--provider",
        choices=["reference", "openai", "anthropic", "gemini"],
        default="reference",
    )
    ap.add_argument(
        "--models",
        nargs="+",
        default=None,
        help="Model name(s) (space- or comma-separated).",
    )
    ap.add_argument(
        "--lang",
        choices=["faro", "rust", "zig", "both"],
        default="faro",
    )
    ap.add_argument("--categories", nargs="+", default=None)
    ap.add_argument("--problems", nargs="+", default=None)
    ap.add_argument("--samples", type=int, default=5)
    ap.add_argument("--max-rounds", type=int, default=3)
    ap.add_argument("--manifest", type=Path, default=DEFAULT_MANIFEST_PATH)
    ap.add_argument("--out", type=Path, default=None)
    args = ap.parse_args(argv)

    langs = ["faro", "rust"] if args.lang == "both" else [args.lang]
    models = _split_csv_args(args.models)
    categories = _split_csv_args(args.categories)
    problems = _split_csv_args(args.problems)

    out_path = args.out
    if out_path is None:
        stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
        out_path = REPO_ROOT / "results" / "phase0b" / f"{args.provider}_{stamp}" / "trials.jsonl"

    trials = run_eval(
        provider_name=args.provider,
        models=models or None,
        langs=langs,
        categories=categories or None,
        problem_ids=problems or None,
        samples=args.samples,
        max_rounds=args.max_rounds,
        manifest_path=args.manifest,
        out_path=out_path,
    )
    passed = sum(1 for t in trials if t["passed"])
    print(f"Completed {len(trials)} trial(s) ({passed}/{len(trials)} passed). Output: {out_path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

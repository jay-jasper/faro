"""Phase 0a LLM evaluation runner with multi-round compiler-JSON repair loop."""

from __future__ import annotations

import argparse
from collections import defaultdict
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import re
import sys
import urllib.error
import urllib.request
from typing import Any, Callable

if __package__ in (None, ""):
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
    from phase0a.checker import (
        CheckOutcome,
        check_faro_source,
        check_rust_source,
        ensure_faro_binary,
    )
    from phase0a.workarounds import WorkaroundFinding, detect_workarounds
else:
    from .checker import (
        CheckOutcome,
        check_faro_source,
        check_rust_source,
        ensure_faro_binary,
    )
    from .workarounds import WorkaroundFinding, detect_workarounds

REPO_ROOT = Path(__file__).resolve().parents[2]
DEFAULT_PHASE0A_DIR = REPO_ROOT / "bench" / "phase0a"
DEFAULT_MANIFEST_PATH = DEFAULT_PHASE0A_DIR / "manifest.json"
DEFAULT_RUST_BASELINE_DIR = DEFAULT_PHASE0A_DIR / "rust_baseline"

_FENCE_RE = re.compile(
    r"^[ \t]*```([^\n]*)\n(.*?)^[ \t]*```[ \t]*$",
    re.MULTILINE | re.DOTALL,
)
_SECTION_HEADING_RE = re.compile(r"^##\s+(.+?)\s*$", re.MULTILINE)


class Provider:
    """Abstract LLM provider interface for Phase 0a evaluation."""

    def generate(
        self,
        system_prompt: str,
        messages: list[dict[str, str]],
        model: str,
    ) -> str:
        raise NotImplementedError


class MockProvider(Provider):
    """Deterministic provider returning scripted responses for tests."""

    def __init__(self, responses: list[str] | tuple[str, ...] | dict[str, Any]):
        self._seq: list[str] | None = None
        self._seq_idx = 0
        self._keyed: dict[str, list[str]] | None = None
        self._key_idx: dict[str, int] = defaultdict(int)
        self.calls: list[dict[str, Any]] = []

        if isinstance(responses, dict):
            self._keyed = {
                str(k): ([v] if isinstance(v, str) else list(v))
                for k, v in responses.items()
            }
        else:
            self._seq = list(responses)

    def generate(
        self,
        system_prompt: str,
        messages: list[dict[str, str]],
        model: str,
    ) -> str:
        self.calls.append(
            {
                "system_prompt": system_prompt,
                "messages": [dict(m) for m in messages],
                "model": model,
            }
        )
        if self._seq is not None:
            if self._seq_idx >= len(self._seq):
                raise RuntimeError(
                    f"MockProvider exhausted after {len(self._seq)} call(s)"
                )
            resp = self._seq[self._seq_idx]
            self._seq_idx += 1
            return resp

        assert self._keyed is not None
        first_msg = messages[0]["content"] if messages else ""
        chosen_key: str | None = None
        if model in self._keyed:
            chosen_key = model
        else:
            for key in self._keyed:
                if key not in ("default", "*") and key in first_msg:
                    chosen_key = key
                    break
        if chosen_key is None:
            if "default" in self._keyed:
                chosen_key = "default"
            elif "*" in self._keyed:
                chosen_key = "*"
        if chosen_key is None:
            raise RuntimeError(f"MockProvider has no matching script for model={model!r}")

        seq = self._keyed[chosen_key]
        idx = self._key_idx[chosen_key]
        if idx >= len(seq):
            raise RuntimeError(
                f"MockProvider exhausted key {chosen_key!r} after {len(seq)} call(s)"
            )
        self._key_idx[chosen_key] += 1
        return seq[idx]


class ReferenceProvider(Provider):
    """Offline deterministic provider returning gold reference solutions."""

    def __init__(
        self,
        phase0a_dir: Path | None = None,
        manifest: dict | None = None,
    ):
        self.phase0a_dir = phase0a_dir or DEFAULT_PHASE0A_DIR
        if manifest is None:
            manifest = json.loads(
                (self.phase0a_dir / "manifest.json").read_text(encoding="utf-8")
            )
        self.manifest = manifest
        self._problems = list(manifest.get("problems", []))
        self._prompt_cache: dict[str, str] = {}
        for prob in self._problems:
            p_path = self.phase0a_dir / prob["prompt_file"]
            if p_path.is_file():
                self._prompt_cache[prob["id"]] = p_path.read_text(encoding="utf-8")

    @staticmethod
    def _infer_lang(system_prompt: str, first_user_msg: str) -> str:
        combined = f"{system_prompt}\n{first_user_msg}"
        if (
            "Target language: rust" in first_user_msg
            or "## Rust API Contract" in first_user_msg
            or "Rust Phase 0a Baseline Primer" in system_prompt
            or "faro_rust_baseline" in system_prompt
        ) and "## Faro API Contract" not in first_user_msg:
            return "rust"
        if (
            "Target language: faro" in first_user_msg
            or "## Faro API Contract" in first_user_msg
            or "view struct" in system_prompt
        ):
            return "faro"
        if "Rust" in combined and "Faro" not in system_prompt:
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
        raise KeyError("ReferenceProvider could not identify problem from prompt text")

    def generate(
        self,
        system_prompt: str,
        messages: list[dict[str, str]],
        model: str,
    ) -> str:
        first_msg = messages[0]["content"] if messages else ""
        prob = self._match_problem(first_msg)
        lang = self._infer_lang(system_prompt, first_msg)
        ref_rel = prob["faro_reference"] if lang == "faro" else prob["rust_reference"]
        source = (self.phase0a_dir / ref_rel).read_text(encoding="utf-8").strip()
        return f"```{lang}\n{source}\n```"


def _post_json(url: str, headers: dict[str, str], payload: dict[str, Any]) -> dict[str, Any]:
    body = json.dumps(payload).encode("utf-8")
    req_headers = {"Content-Type": "application/json", **headers}
    req = urllib.request.Request(url, data=body, headers=req_headers, method="POST")
    try:
        with urllib.request.urlopen(req, timeout=120) as resp:
            raw = resp.read().decode("utf-8")
    except urllib.error.HTTPError as exc:
        err_body = exc.read().decode("utf-8", errors="replace")
        raise RuntimeError(f"HTTP {exc.code} from {url}: {err_body}") from exc
    except urllib.error.URLError as exc:
        raise RuntimeError(f"Request to {url} failed: {exc.reason}") from exc

    try:
        parsed = json.loads(raw)
    except json.JSONDecodeError as exc:
        raise RuntimeError(f"Invalid JSON response from {url}: {exc}") from exc
    if not isinstance(parsed, dict):
        raise RuntimeError(f"Expected JSON object from {url}, got {type(parsed).__name__}")
    return parsed


class OpenAICompatProvider(Provider):
    """OpenAI Chat Completions compatible provider (stdlib urllib)."""

    def __init__(self, api_key: str | None = None, base_url: str | None = None):
        self.api_key = api_key if api_key is not None else os.environ.get("OPENAI_API_KEY", "")
        raw_url = (
            base_url
            if base_url is not None
            else os.environ.get("OPENAI_BASE_URL", "https://api.openai.com/v1/chat/completions")
        )
        stripped = raw_url.rstrip("/")
        if stripped.endswith("/chat/completions"):
            self.base_url = stripped
        else:
            self.base_url = f"{stripped}/chat/completions"

    def generate(
        self,
        system_prompt: str,
        messages: list[dict[str, str]],
        model: str,
    ) -> str:
        if not self.api_key:
            raise RuntimeError("OPENAI_API_KEY is required for OpenAICompatProvider")
        full_messages: list[dict[str, str]] = []
        if system_prompt:
            full_messages.append({"role": "system", "content": system_prompt})
        full_messages.extend(messages)
        data = _post_json(
            self.base_url,
            {"Authorization": f"Bearer {self.api_key}"},
            {"model": model, "messages": full_messages},
        )
        try:
            content = data["choices"][0]["message"]["content"]
        except (KeyError, IndexError, TypeError) as exc:
            raise RuntimeError(f"Unexpected OpenAI response shape: {data}") from exc
        if content is None:
            raise RuntimeError("OpenAI-compatible response contained null content")
        if isinstance(content, list):
            return "".join(
                part.get("text", "") for part in content if isinstance(part, dict)
            )
        return str(content)


class AnthropicProvider(Provider):
    """Anthropic Messages API provider (stdlib urllib)."""

    def __init__(
        self,
        api_key: str | None = None,
        base_url: str = "https://api.anthropic.com/v1/messages",
        max_tokens: int = 8192,
    ):
        self.api_key = api_key if api_key is not None else os.environ.get("ANTHROPIC_API_KEY", "")
        self.base_url = base_url
        self.max_tokens = max_tokens

    def generate(
        self,
        system_prompt: str,
        messages: list[dict[str, str]],
        model: str,
    ) -> str:
        if not self.api_key:
            raise RuntimeError("ANTHROPIC_API_KEY is required for AnthropicProvider")
        payload: dict[str, Any] = {
            "model": model,
            "max_tokens": self.max_tokens,
            "messages": messages,
        }
        if system_prompt:
            payload["system"] = system_prompt
        data = _post_json(
            self.base_url,
            {
                "x-api-key": self.api_key,
                "anthropic-version": "2023-06-01",
            },
            payload,
        )
        blocks = data.get("content")
        if not isinstance(blocks, list):
            raise RuntimeError(f"Unexpected Anthropic response shape: {data}")
        return "".join(
            block.get("text", "")
            for block in blocks
            if isinstance(block, dict) and block.get("type") == "text"
        )


class GeminiProvider(Provider):
    """Google Gemini generateContent API provider (stdlib urllib)."""

    def __init__(
        self,
        api_key: str | None = None,
        base_url: str = "https://generativelanguage.googleapis.com/v1beta",
    ):
        self.api_key = api_key if api_key is not None else os.environ.get("GEMINI_API_KEY", "")
        self.base_url = base_url.rstrip("/")

    def generate(
        self,
        system_prompt: str,
        messages: list[dict[str, str]],
        model: str,
    ) -> str:
        if not self.api_key:
            raise RuntimeError("GEMINI_API_KEY is required for GeminiProvider")
        contents: list[dict[str, Any]] = []
        for msg in messages:
            role = "model" if msg.get("role") == "assistant" else "user"
            contents.append({"role": role, "parts": [{"text": msg.get("content", "")}]})
        payload: dict[str, Any] = {"contents": contents}
        if system_prompt:
            payload["system_instruction"] = {"parts": [{"text": system_prompt}]}

        url = f"{self.base_url}/models/{model}:generateContent"
        data = _post_json(url, {"x-goog-api-key": self.api_key}, payload)
        try:
            parts = data["candidates"][0]["content"]["parts"]
        except (KeyError, IndexError, TypeError) as exc:
            raise RuntimeError(f"Unexpected Gemini response shape: {data}") from exc
        return "".join(
            part.get("text", "") for part in parts if isinstance(part, dict)
        )


def extract_code_block(response: str, lang: str) -> str:
    """Extract fenced code block matching `lang` (or generic ```), else stripped raw text."""
    normalized = response.replace("\r\n", "\n").replace("\r", "\n")
    target_tags = {"rust", "rs"} if lang.lower() == "rust" else {lang.lower()}

    tagged_matches: list[str] = []
    generic_matches: list[str] = []

    for match in _FENCE_RE.finditer(normalized):
        head = match.group(1).strip().split(",", 1)[0].strip()
        tag = head.split()[0].lower() if head else ""
        body = match.group(2).strip()
        if tag in target_tags:
            tagged_matches.append(body)
        elif tag == "":
            generic_matches.append(body)

    if tagged_matches:
        return max(tagged_matches, key=len)
    if generic_matches:
        return max(generic_matches, key=len)
    return normalized.strip()


# The tasks were written for the `View` in the compiler; programs today use the one of `std/ui`.
UI_OF_THE_TASKS = (
    '- `ui` (all `uses [Alloc]`): `ui.text(String) -> View, ui.vstack(gap: u32, take children: Vec<View>)'
    ' -> View, ui.hstack(gap: u32, take children: Vec<View>) -> View, ui.button(label: String, take on_cl'
    'ick: fn() uses [Ui]) -> View, ui.input(value: String, take on_change: fn(String) uses [Ui]) -> View,'
    ' ui.checkbox(checked: bool, take on_toggle: fn(bool) uses [Ui]) -> View`'
)


def build_system_prompt(repo_root: Path, lang: str) -> str:
    """Load the language primer (+ std-card for Faro) as the system prompt."""
    if lang == "faro":
        primer = (repo_root / "spec" / "ai-primer.md").read_text(encoding="utf-8").strip()
        std_card = (repo_root / "spec" / "ai-std-card.md").read_text(encoding="utf-8").strip()
        std_card += "\n" + UI_OF_THE_TASKS
        return (
            f"{primer}\n\n{std_card}\n\n"
            "## Output Format\n"
            "Return the complete solution inside a single ```faro code block matching the exact Faro API contract."
        )
    if lang == "rust":
        primer = (
            repo_root / "bench" / "phase0a" / "rust_baseline" / "rust-primer.md"
        ).read_text(encoding="utf-8").strip()
        return (
            f"{primer}\n\n"
            "## Output Format\n"
            "Return the complete solution inside a single ```rust code block matching the exact Rust API contract."
        )
    raise ValueError(f"Unsupported language: {lang!r}")


def _strip_other_lang_contract(prompt_md: str, lang: str) -> str:
    """Remove the other language's `## <Lang> API Contract` section to keep prompts focused."""
    drop_heading = "Rust API Contract" if lang == "faro" else "Faro API Contract"
    matches = list(_SECTION_HEADING_RE.finditer(prompt_md))
    for idx, match in enumerate(matches):
        if match.group(1).strip() == drop_heading:
            start = match.start()
            end = matches[idx + 1].start() if idx + 1 < len(matches) else len(prompt_md)
            cleaned = (prompt_md[:start].rstrip() + "\n\n" + prompt_md[end:].lstrip()).strip()
            return cleaned
    return prompt_md.strip()


def build_problem_prompt(problem: dict, phase0a_dir: Path, lang: str) -> str:
    """Build the initial user prompt for a benchmark problem in the target language."""
    raw_prompt = (phase0a_dir / problem["prompt_file"]).read_text(encoding="utf-8")
    focused = _strip_other_lang_contract(raw_prompt, lang)
    lang_label = "Faro" if lang == "faro" else "Rust"
    return (
        f"{focused}\n\n"
        f"Target language: {lang}\n"
        f"Problem ID: {problem['id']}\n"
        f"Implement the complete {lang_label} solution in a single ```{lang} code block."
    )


def _summarize_round(round_idx: int, outcome: CheckOutcome) -> dict[str, Any]:
    error_codes: list[str] = []
    verified_patch_count = 0
    total_patch_count = 0

    for diag in outcome.diagnostics:
        if not isinstance(diag, dict):
            continue
        code = diag.get("code")
        if isinstance(code, str) and code:
            error_codes.append(code)
        patches = diag.get("verified_patches")
        if isinstance(patches, list):
            total_patch_count += len(patches)
            verified_patch_count += sum(
                1 for p in patches if isinstance(p, dict) and p.get("verified") is True
            )

    return {
        "round": round_idx,
        "elapsed_ms": outcome.elapsed_ms,
        "ok": outcome.ok,
        "compiler_ok": outcome.compiler_ok,
        "compliance_errors": list(outcome.compliance_errors),
        "error_codes": error_codes,
        "verified_patch_count": verified_patch_count,
        "total_patch_count": total_patch_count,
    }


def _serialize_workarounds(findings: list[WorkaroundFinding]) -> list[dict[str, Any]]:
    return [
        {
            "rule_family": f.rule_family,
            "pattern": f.pattern,
            "count": f.count,
            "detail": f.detail,
        }
        for f in findings
    ]


def _build_repair_feedback(outcome: CheckOutcome, lang: str) -> str:
    feedback = outcome.raw_feedback.strip() or "Compilation or compliance check failed."
    return (
        "Your previous submission failed verification with the following compiler/compliance diagnostics:\n\n"
        f"{feedback}\n\n"
        f"Fix all errors and return the complete corrected solution in a single ```{lang} code block."
    )


def run_trial(
    problem: dict,
    lang: str,
    model: str,
    sample_idx: int,
    provider: Provider,
    checker_fn: Callable[[str, dict], CheckOutcome],
    system_prompt: str,
    prompt_text: str,
    max_rounds: int = 3,
) -> dict[str, Any]:
    """Run round 0 generation plus up to `max_rounds` compiler-feedback repair rounds."""
    messages: list[dict[str, str]] = [{"role": "user", "content": prompt_text}]
    rounds: list[dict[str, Any]] = []
    passed = False
    passed_round: int | None = None
    final_code = ""

    for round_idx in range(max_rounds + 1):
        raw_response = provider.generate(system_prompt, messages, model)
        code = extract_code_block(raw_response, lang)
        final_code = code
        outcome = checker_fn(code, problem)
        rounds.append(_summarize_round(round_idx, outcome))

        if outcome.ok:
            passed = True
            passed_round = round_idx
            break

        if round_idx < max_rounds:
            messages.append({"role": "assistant", "content": raw_response})
            messages.append(
                {"role": "user", "content": _build_repair_feedback(outcome, lang)}
            )

    workarounds = _serialize_workarounds(
        detect_workarounds(final_code, problem["category"], lang=lang)
    )
    repair_rounds = passed_round if passed else None
    penalized_repair_rounds = repair_rounds if repair_rounds is not None else max_rounds + 1

    return {
        "problem_id": problem["id"],
        "category": problem["category"],
        "lang": lang,
        "model": model,
        "sample_idx": sample_idx,
        "max_rounds": max_rounds,
        "passed": passed,
        "passed_round": passed_round,
        "repair_rounds": repair_rounds,
        "penalized_repair_rounds": penalized_repair_rounds,
        "rounds": rounds,
        "workarounds": workarounds,
    }


def _create_provider(provider_name: str, phase0a_dir: Path, manifest: dict) -> Provider:
    if provider_name == "reference":
        return ReferenceProvider(phase0a_dir=phase0a_dir, manifest=manifest)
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
    rust_target_dir: Path | None = None,
    deny_rust_warnings: bool = False,
) -> list[dict[str, Any]]:
    """Run Phase 0a evaluation trials across the selected problems, languages, and models."""
    phase0a_dir = manifest_path.parent
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))

    active_provider = provider or _create_provider(provider_name, phase0a_dir, manifest)
    active_langs = langs or ["faro", "rust"]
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

    checkers: dict[str, Callable[[str, dict], CheckOutcome]] = {}
    system_prompts: dict[str, str] = {}

    if "faro" in active_langs:
        faro_bin = ensure_faro_binary(repo_root)
        checkers["faro"] = lambda src, prob, fb=faro_bin: check_faro_source(src, prob, fb)
        system_prompts["faro"] = build_system_prompt(repo_root, "faro")

    if "rust" in active_langs:
        baseline_dir = phase0a_dir / "rust_baseline"
        checkers["rust"] = lambda src, prob, bd=baseline_dir, td=rust_target_dir, dw=deny_rust_warnings: check_rust_source(
            src, prob, bd, target_dir=td, deny_warnings=dw
        )
        system_prompts["rust"] = build_system_prompt(repo_root, "rust")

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
                    prompt_text = build_problem_prompt(prob, phase0a_dir, lang)
                    for sample_idx in range(samples):
                        trial = run_trial(
                            prob,
                            lang,
                            model,
                            sample_idx,
                            active_provider,
                            checker_fn,
                            sys_prompt,
                            prompt_text,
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
    ap = argparse.ArgumentParser(description="Run Phase 0a benchmark evaluation.")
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
    ap.add_argument("--lang", choices=["faro", "rust", "both"], default="both")
    ap.add_argument("--categories", nargs="+", default=None)
    ap.add_argument("--problems", nargs="+", default=None)
    ap.add_argument("--samples", type=int, default=5)
    ap.add_argument("--max-rounds", type=int, default=3)
    ap.add_argument("--manifest", type=Path, default=DEFAULT_MANIFEST_PATH)
    ap.add_argument("--out", type=Path, default=None)
    ap.add_argument(
        "--deny-rust-warnings",
        action="store_true",
        default=False,
        help="Treat Rust compiler warnings as errors during evaluation.",
    )
    args = ap.parse_args(argv)

    langs = ["faro", "rust"] if args.lang == "both" else [args.lang]
    models = _split_csv_args(args.models)
    categories = _split_csv_args(args.categories)
    problems = _split_csv_args(args.problems)

    out_path = args.out
    if out_path is None:
        stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
        out_path = REPO_ROOT / "results" / "phase0a" / f"{args.provider}_{stamp}" / "trials.jsonl"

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
        deny_rust_warnings=args.deny_rust_warnings,
    )
    passed = sum(1 for t in trials if t["passed"])
    print(f"Completed {len(trials)} trial(s) ({passed}/{len(trials)} passed). Output: {out_path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

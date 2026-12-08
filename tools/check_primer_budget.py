#!/usr/bin/env python3
"""Verify ai-primer.md token budget, 41-keyword coverage, and syntax validity of all Faro blocks."""

from __future__ import annotations

import argparse
import math
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import grammar_parse_smoke as smoke

PRIMER_HARD_LIMIT = 6000
STD_CARD_HARD_LIMIT = 1500

_FENCE_RE = re.compile(r"^```faro\n(.*?)^```", re.MULTILINE | re.DOTALL)
_TOKEN_CHUNK_RE = re.compile(r"[A-Za-z_][A-Za-z0-9_]*|[0-9]+|[^\sA-Za-z0-9_]")


def estimate_tokens(text: str) -> int:
    """Conservative BPE token estimator (uses tiktoken cl100k_base if installed, else max(char/3.2, lexeme*1.1))."""
    try:
        import tiktoken  # type: ignore

        enc = tiktoken.get_encoding("cl100k_base")
        return len(enc.encode(text))
    except ImportError:
        char_est = math.ceil(len(text) / 3.2)
        chunk_est = math.ceil(len(_TOKEN_CHUNK_RE.findall(text)) * 1.1)
        return max(char_est, chunk_est)


def extract_faro_blocks(markdown: str) -> list[tuple[int, str]]:
    blocks: list[tuple[int, str]] = []
    for m in _FENCE_RE.finditer(markdown):
        line_no = markdown[: m.start()].count("\n") + 1
        blocks.append((line_no, m.group(1)))
    return blocks


def check_primer(primer_path: Path, std_card_path: Path, grammar_path: Path) -> list[str]:
    errors: list[str] = []
    primer_text = primer_path.read_text(encoding="utf-8")
    std_text = std_card_path.read_text(encoding="utf-8")

    primer_tokens = estimate_tokens(primer_text)
    if primer_tokens > PRIMER_HARD_LIMIT:
        errors.append(f"{primer_path}: {primer_tokens} tokens exceeds hard cap {PRIMER_HARD_LIMIT}")

    std_tokens = estimate_tokens(std_text)
    if std_tokens > STD_CARD_HARD_LIMIT:
        errors.append(f"{std_card_path}: {std_tokens} tokens exceeds hard cap {STD_CARD_HARD_LIMIT}")

    # Verify all 41 reserved keywords are explicitly documented in ai-primer.md
    missing_kw = sorted(
        kw for kw in smoke.KEYWORDS if not re.search(rf"`{re.escape(kw)}`", primer_text)
    )
    if missing_kw:
        errors.append(f"{primer_path}: missing keyword(s) in backticks: {', '.join(missing_kw)}")

    # Parse every ```faro``` block in ai-primer.md against the strict LL(1) grammar
    parser = smoke.LL1SmokeParser(grammar_path)
    blocks = extract_faro_blocks(primer_text)
    if not blocks:
        errors.append(f"{primer_path}: expected at least one ```faro``` code example")
    for line_no, code in blocks:
        try:
            parser.parse(code, f"{primer_path}:{line_no}")
        except smoke.ParseError as exc:
            errors.append(f"Invalid Faro snippet in {primer_path} (block at line {line_no}): {exc}")

    return errors


def main(argv: list[str] | None = None) -> int:
    repo_root = Path(__file__).resolve().parents[1]
    ap = argparse.ArgumentParser(description="Verify Faro AI primer budget and embedded examples.")
    ap.add_argument("--primer", type=Path, default=repo_root / "spec" / "ai-primer.md")
    ap.add_argument("--std-card", type=Path, default=repo_root / "spec" / "ai-std-card.md")
    ap.add_argument("--grammar", type=Path, default=repo_root / "spec" / "grammar" / "faro.ebnf")
    args = ap.parse_args(argv)

    errors = check_primer(args.primer, args.std_card, args.grammar)
    primer_toks = estimate_tokens(args.primer.read_text(encoding="utf-8"))
    std_toks = estimate_tokens(args.std_card.read_text(encoding="utf-8"))
    if errors:
        for e in errors:
            print(f"FAIL: {e}", file=sys.stderr)
        return 1
    print(
        f"OK: {args.primer} (~{primer_toks} tokens <= {PRIMER_HARD_LIMIT}), "
        f"{args.std_card} (~{std_toks} tokens <= {STD_CARD_HARD_LIMIT}), "
        f"all 41 keywords present, all embedded Faro blocks parse cleanly."
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

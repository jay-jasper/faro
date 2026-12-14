"""Phase 0b benchmark checking, evaluation runner, gate reporting, and suite verification."""

from .checker import (
    Phase0bCheckOutcome,
    check_faro_phase0b,
    check_rust_phase0b,
    check_zig_phase0b,
    ensure_faro_binary,
)
from .eval_runner import (
    AnthropicProvider,
    GeminiProvider,
    MockProvider,
    OpenAICompatProvider,
    Phase0bReferenceProvider,
    Provider,
    build_phase0b_problem_prompt,
    build_system_prompt,
    extract_code_block,
    run_eval,
    run_phase0b_trial,
)
from .gate_report import compute_phase0b_gate_report, render_markdown

__all__ = [
    "AnthropicProvider",
    "GeminiProvider",
    "MockProvider",
    "OpenAICompatProvider",
    "Phase0bCheckOutcome",
    "Phase0bReferenceProvider",
    "Provider",
    "build_phase0b_problem_prompt",
    "build_system_prompt",
    "check_faro_phase0b",
    "check_rust_phase0b",
    "check_zig_phase0b",
    "compute_phase0b_gate_report",
    "ensure_faro_binary",
    "extract_code_block",
    "render_markdown",
    "run_eval",
    "run_phase0b_trial",
]

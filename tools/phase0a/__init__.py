"""Phase 0a benchmark checking, structural compliance, and workaround detection."""

from .checker import (
    CheckOutcome,
    check_compliance,
    check_faro_source,
    check_rust_source,
    ensure_faro_binary,
    strip_comments_and_strings,
)
from .eval_runner import (
    AnthropicProvider,
    GeminiProvider,
    MockProvider,
    OpenAICompatProvider,
    Provider,
    ReferenceProvider,
    build_problem_prompt,
    build_system_prompt,
    extract_code_block,
    run_eval,
    run_trial,
)
from .gate_report import compute_gate_report, render_markdown
from .workarounds import WorkaroundFinding, detect_workarounds

__all__ = [
    "AnthropicProvider",
    "CheckOutcome",
    "GeminiProvider",
    "MockProvider",
    "OpenAICompatProvider",
    "Provider",
    "ReferenceProvider",
    "WorkaroundFinding",
    "build_problem_prompt",
    "build_system_prompt",
    "check_compliance",
    "check_faro_source",
    "check_rust_source",
    "compute_gate_report",
    "detect_workarounds",
    "ensure_faro_binary",
    "extract_code_block",
    "render_markdown",
    "run_eval",
    "run_trial",
    "strip_comments_and_strings",
]

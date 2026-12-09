"""Phase 0a benchmark checking, structural compliance, and workaround detection."""

from .checker import (
    CheckOutcome,
    check_compliance,
    check_faro_source,
    check_rust_source,
    ensure_faro_binary,
    strip_comments_and_strings,
)
from .workarounds import WorkaroundFinding, detect_workarounds

__all__ = [
    "CheckOutcome",
    "WorkaroundFinding",
    "check_compliance",
    "check_faro_source",
    "check_rust_source",
    "detect_workarounds",
    "ensure_faro_binary",
    "strip_comments_and_strings",
]

"""Static workaround detector for Phase 0a Faro and Rust solutions."""

from __future__ import annotations

from dataclasses import dataclass
import re

from .checker import (
    expand_cap_names,
    find_matching_brace,
    parse_cap_aliases,
    skip_balanced,
    skip_generic_angles,
    strip_comments_and_strings,
)


@dataclass
class WorkaroundFinding:
    rule_family: str
    pattern: str
    count: int
    detail: str


_CONSTRUCTOR_NAME_RE = re.compile(r"^(?:new|init|create|make|empty|default)(?:_|$)")
_OFFSET_FIELD_RE = re.compile(
    r"(?:^|_)(?:start|end|begin|stop|pos|len|offset|idx|index)(?:_|$)"
)


def _extract_fn_signatures(cleaned: str) -> list[tuple[str, str, str]]:
    """Return list of (fn_name, params_str, return_type_str) from stripped source."""
    sigs: list[tuple[str, str, str]] = []
    n = len(cleaned)
    for match in re.finditer(r"\bfn\s+([A-Za-z_]\w*)", cleaned):
        fn_name = match.group(1)
        pos = match.end()
        while pos < n and cleaned[pos].isspace():
            pos += 1
        if pos < n and cleaned[pos] == "<":
            pos = skip_generic_angles(cleaned, pos)
            while pos < n and cleaned[pos].isspace():
                pos += 1
        if pos >= n or cleaned[pos] != "(":
            continue
        params_end = skip_balanced(cleaned, pos, "(", ")")
        params_str = cleaned[pos + 1 : params_end - 1]

        tail_start = params_end
        tail_end = tail_start
        while tail_end < n and cleaned[tail_end] not in ("{", ";"):
            tail_end += 1
        tail = cleaned[tail_start:tail_end]

        where_match = re.search(r"\bwhere\b", tail)
        before_where = tail[: where_match.start()] if where_match else tail

        ret_str = ""
        arrow_idx = before_where.find("->")
        if arrow_idx != -1:
            ret_str = before_where[arrow_idx + 2 :].strip()

        sigs.append((fn_name, params_str, ret_str))
    return sigs


def _extract_structs(cleaned: str) -> list[tuple[str | None, str, str]]:
    """Return list of (qualifier, struct_name, body_str) from stripped source."""
    structs: list[tuple[str | None, str, str]] = []
    pattern = re.compile(r"\b(?:pub\s+)?(?:(view|unique)\s+)?struct\s+([A-Za-z_]\w*)")
    n = len(cleaned)
    for match in pattern.finditer(cleaned):
        qualifier = match.group(1)
        struct_name = match.group(2)
        pos = match.end()
        while pos < n and cleaned[pos].isspace():
            pos += 1
        if pos < n and cleaned[pos] == "<":
            pos = skip_generic_angles(cleaned, pos)
            while pos < n and cleaned[pos].isspace():
                pos += 1
        if re.match(r"where\b", cleaned[pos:]):
            pos += 5
            while pos < n and cleaned[pos] not in ("{", ";"):
                if cleaned[pos] == "<":
                    pos = skip_generic_angles(cleaned, pos)
                elif cleaned[pos] == "(":
                    pos = skip_balanced(cleaned, pos, "(", ")")
                elif cleaned[pos] == "[":
                    pos = skip_balanced(cleaned, pos, "[", "]")
                else:
                    pos += 1
        if pos < n and cleaned[pos] == "{":
            close_idx = find_matching_brace(cleaned, pos)
            structs.append((qualifier, struct_name, cleaned[pos + 1 : close_idx]))
    return structs


def _detect_offset_only_structs(cleaned: str) -> list[str]:
    """Return names of parser structs storing usize offset/index fields with no view/str field."""
    structs = _extract_structs(cleaned)
    view_struct_names = {name for qual, name, _ in structs if qual == "view"}
    view_type_parts = [
        r"\bstr\b",
        r"\bSlice\b",
        r"&\s*(?:'[A-Za-z_]\w*\s+)?\[\s*u8\s*\]",
    ] + [rf"\b{re.escape(name)}\b" for name in sorted(view_struct_names)]
    has_view_type_re = re.compile("|".join(view_type_parts))

    flagged: list[str] = []
    for _, struct_name, body in structs:
        fields = re.findall(r"\b([A-Za-z_]\w*)\s*:\s*([^,\n]+)", body)
        if not fields:
            continue
        if any(has_view_type_re.search(ftype) for _, ftype in fields):
            continue
        usize_fields = [fname for fname, ftype in fields if re.search(r"\busize\b", ftype)]
        if len(usize_fields) >= 2:
            flagged.append(struct_name)
        elif len(usize_fields) == len(fields) and any(
            _OFFSET_FIELD_RE.search(fname) for fname in usize_fields
        ):
            flagged.append(struct_name)
    return flagged


def _detect_index_bypass_view(
    cleaned: str,
    sigs: list[tuple[str, str, str]],
    category: str,
    lang: str,
) -> WorkaroundFinding | None:
    if category != "parsers":
        return None

    tuple_returns = {
        name for name, _, ret in sigs if re.search(r"\(\s*usize\s*,\s*usize\s*\)", ret)
    }
    usize_bypass_returns: set[str] = set()
    if lang == "faro" and not re.search(r"\b(?:pub\s+)?view\s+struct\b", cleaned):
        usize_bypass_returns = {
            name for name, _, ret in sigs if re.search(r"\busize\b", ret)
        }

    fn_hits = sorted(tuple_returns | usize_bypass_returns)
    struct_hits = sorted(set(_detect_offset_only_structs(cleaned)))
    if not fn_hits and not struct_hits:
        return None

    detail_parts: list[str] = []
    if fn_hits:
        detail_parts.append(
            f"functions returning span indices instead of views: {', '.join(fn_hits)}"
        )
    if struct_hits:
        detail_parts.append(
            f"offset-only structs without view/str fields: {', '.join(struct_hits)}"
        )

    return WorkaroundFinding(
        rule_family="§4.4 views",
        pattern="index_bypass_view",
        count=len(fn_hits) + len(struct_hits),
        detail="; ".join(detail_parts),
    )


def _detect_redundant_copy(
    cleaned: str,
    category: str,
    lang: str,
) -> WorkaroundFinding | None:
    if category not in ("parsers", "graphs"):
        return None

    details: list[str] = []
    total = 0

    copy_hits = len(re.findall(r"\.\s*copy\s*\(", cleaned))
    if copy_hits:
        total += copy_hits
        details.append(f".copy() x{copy_hits}")

    to_string_hits = len(re.findall(r"\.\s*to_string\s*\(", cleaned))
    if to_string_hits:
        total += to_string_hits
        details.append(f".to_string() x{to_string_hits}")

    if category == "parsers":
        if lang == "rust":
            rust_alloc_patterns = [
                (r"\.\s*to_owned\s*\(", ".to_owned()"),
                (r"\.\s*clone\s*\(", ".clone()"),
                (r"\b(?:Vec|String|Box|Rc|Arc)\b", "alloc type"),
                (r"\b(?:vec|format)\s*!", "alloc macro"),
            ]
            for pat, label in rust_alloc_patterns:
                hits = len(re.findall(pat, cleaned))
                if hits:
                    total += hits
                    details.append(f"{label} x{hits}")
        elif lang == "faro":
            aliases = parse_cap_aliases(cleaned)
            alloc_hits = 0
            for m in re.finditer(r"\buses\s*\[([^\]]*)\]", cleaned):
                clause_caps = [c.strip() for c in m.group(1).split(",") if c.strip()]
                if "Alloc" in expand_cap_names(clause_caps, aliases):
                    alloc_hits += 1
            if alloc_hits:
                total += alloc_hits
                details.append(f"uses [Alloc] x{alloc_hits}")

    if total == 0:
        return None

    return WorkaroundFinding(
        rule_family="§4.2/§4.4 ownership",
        pattern="redundant_copy",
        count=total,
        detail=", ".join(details),
    )


def _detect_unsafe_escape_hatch(cleaned: str) -> WorkaroundFinding | None:
    hits = len(re.findall(r"\bunsafe\b", cleaned))
    if hits == 0:
        return None
    return WorkaroundFinding(
        rule_family="§5.7 safety",
        pattern="unsafe_escape_hatch",
        count=hits,
        detail=f"Found {hits} `unsafe` occurrence(s)",
    )


def _detect_whole_store_clone(
    cleaned: str,
    sigs: list[tuple[str, str, str]],
    category: str,
) -> WorkaroundFinding | None:
    if category != "graphs":
        return None

    reasons: list[str] = []
    total = 0

    returned_store_fns: list[str] = []
    store_param_names: set[str] = set()
    for fn_name, params_str, ret_str in sigs:
        for param_match in re.finditer(
            r"\b([A-Za-z_]\w*)\s*:\s*(?:&(?:mut\s+)?)?Store\s*<",
            params_str,
        ):
            store_param_names.add(param_match.group(1))

        if re.search(r"\bStore\s*<", ret_str):
            has_store_param = bool(re.search(r"\bStore\s*<", params_str))
            is_ctor = (not has_store_param) and bool(_CONSTRUCTOR_NAME_RE.match(fn_name))
            if not is_ctor:
                returned_store_fns.append(fn_name)

    if returned_store_fns:
        total += len(returned_store_fns)
        reasons.append(f"functions returning Store<...>: {', '.join(returned_store_fns)}")

    store_ident_pattern = (
        "|".join(sorted({re.escape(name) for name in store_param_names} | {r"\w*store\w*"}))
    )
    clone_matches = re.findall(
        rf"\b(?:{store_ident_pattern})\s*\.\s*(?:copy|clone)\s*\(",
        cleaned,
        flags=re.IGNORECASE,
    )
    if clone_matches:
        total += len(clone_matches)
        reasons.append(f"store copy/clone x{len(clone_matches)}")

    if total == 0:
        return None

    return WorkaroundFinding(
        rule_family="§4.6 Store+Handle",
        pattern="whole_store_clone",
        count=total,
        detail="; ".join(reasons),
    )


def detect_workarounds(
    source: str,
    category: str,
    lang: str = "faro",
) -> list[WorkaroundFinding]:
    """Detect forbidden Phase 0a workarounds in comment/string-stripped source."""
    cleaned = strip_comments_and_strings(source)
    sigs = _extract_fn_signatures(cleaned)

    findings: list[WorkaroundFinding] = []
    for candidate in (
        _detect_index_bypass_view(cleaned, sigs, category, lang),
        _detect_redundant_copy(cleaned, category, lang),
        _detect_unsafe_escape_hatch(cleaned),
        _detect_whole_store_clone(cleaned, sigs, category),
    ):
        if candidate is not None:
            findings.append(candidate)
    return findings

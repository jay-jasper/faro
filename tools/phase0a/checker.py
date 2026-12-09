"""Compiler wrapper and structural compliance checks for Faro and Rust Phase 0a solutions."""

from __future__ import annotations

from dataclasses import dataclass
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import time


@dataclass
class CheckOutcome:
    ok: bool
    elapsed_ms: int
    compiler_ok: bool
    compliance_errors: list[str]
    diagnostics: list[dict]
    raw_feedback: str


def _match_raw_string(source: str, i: int) -> tuple[int, str] | None:
    """If source[i:] begins a Rust raw string (r\"...\", r#\"...\"#, br\"...\", etc.), return (end_idx, replacement)."""
    n = len(source)
    pos = i
    if source[pos] == "b" and pos + 1 < n and source[pos + 1] == "r":
        if pos > 0 and (source[pos - 1].isalnum() or source[pos - 1] == "_"):
            return None
        pos += 2
    elif source[pos] == "r":
        if pos > 0 and (source[pos - 1].isalnum() or source[pos - 1] == "_"):
            return None
        pos += 1
    else:
        return None

    hashes = 0
    while pos < n and source[pos] == "#":
        hashes += 1
        pos += 1
    if pos >= n or source[pos] != '"':
        return None

    pos += 1
    closing = '"' + ("#" * hashes)
    end = source.find(closing, pos)
    if end == -1:
        newline_count = source[pos:].count("\n")
        return n, '""' + ("\n" * newline_count)
    newline_count = source[pos:end].count("\n")
    return end + len(closing), '""' + ("\n" * newline_count)


def strip_comments_and_strings(source: str) -> str:
    """Strip // line comments, nested /* */ block comments, char literals, and \"...\" strings, preserving newlines."""
    out: list[str] = []
    n = len(source)
    i = 0

    while i < n:
        ch = source[i]

        # Line comment: //...
        if ch == "/" and i + 1 < n and source[i + 1] == "/":
            i += 2
            while i < n and source[i] != "\n":
                i += 1
            continue

        # Block comment: /* ... */ with nesting
        if ch == "/" and i + 1 < n and source[i + 1] == "*":
            depth = 1
            i += 2
            out.append(" ")
            while i < n and depth > 0:
                if source[i] == "/" and i + 1 < n and source[i + 1] == "*":
                    depth += 1
                    i += 2
                elif source[i] == "*" and i + 1 < n and source[i + 1] == "/":
                    depth -= 1
                    i += 2
                else:
                    if source[i] == "\n":
                        out.append("\n")
                    i += 1
            continue

        # Rust raw string literal: r"...", r#"..."#, br"...", br#"..."#
        if ch in ("r", "b"):
            raw_match = _match_raw_string(source, i)
            if raw_match is not None:
                end_idx, replacement = raw_match
                out.append(replacement)
                i = end_idx
                continue

        # Double-quoted string literal: "..."
        if ch == '"':
            i += 1
            newlines = 0
            while i < n:
                c = source[i]
                if c == "\\":
                    if i + 1 < n and source[i + 1] == "\n":
                        newlines += 1
                    i += 2
                    continue
                if c == '"':
                    i += 1
                    break
                if c == "\n":
                    newlines += 1
                i += 1
            out.append('""' + ("\n" * newlines))
            continue

        # Character literal (e.g. 'x', '"', '\\', '\'', '\n', '\x22', '\u{22}') vs Rust lifetime ('a)
        if ch == "'":
            if i + 3 < n and source[i + 1] == "\\" and source[i + 2] != "\n":
                j = i + 3
                limit = min(n, i + 16)
                while j < limit and source[j] not in ("'", "\n"):
                    j += 1
                if j < limit and source[j] == "'":
                    out.append("' '")
                    i = j + 1
                    continue
            elif i + 2 < n and source[i + 1] not in ("'", "\n") and source[i + 2] == "'":
                out.append("' '")
                i += 3
                continue

        out.append(ch)
        i += 1

    return "".join(out)


def find_matching_brace(text: str, open_idx: int) -> int:
    """Return index of matching '}' for '{' at open_idx, or len(text) if unclosed."""
    depth = 1
    i = open_idx + 1
    n = len(text)
    while i < n and depth > 0:
        if text[i] == "{":
            depth += 1
        elif text[i] == "}":
            depth -= 1
        i += 1
    return i - 1 if depth == 0 else n


def _top_level_code(cleaned: str) -> str:
    """Return cleaned code with all brace-enclosed bodies replaced by ' { } '."""
    out: list[str] = []
    depth = 0
    for ch in cleaned:
        if ch == "{":
            if depth == 0:
                out.append(" { ")
            depth += 1
        elif ch == "}":
            if depth > 0:
                depth -= 1
                if depth == 0:
                    out.append(" } ")
        elif depth == 0:
            out.append(ch)
    return "".join(out)


def skip_balanced(text: str, start: int, open_ch: str, close_ch: str) -> int:
    """Given text[start] == open_ch, return index right after its matching close_ch."""
    depth = 1
    i = start + 1
    n = len(text)
    while i < n and depth > 0:
        if text[i] == open_ch:
            depth += 1
        elif text[i] == close_ch:
            depth -= 1
        i += 1
    return i


def skip_generic_angles(text: str, start: int) -> int:
    """Given text[start] == '<', return index right after its matching '>' (ignoring -> / =>)."""
    depth = 1
    i = start + 1
    n = len(text)
    while i < n and depth > 0:
        two = text[i : i + 2]
        if two in ("->", "=>"):
            i += 2
            continue
        ch = text[i]
        if ch == "(":
            i = skip_balanced(text, i, "(", ")")
            continue
        if ch == "[":
            i = skip_balanced(text, i, "[", "]")
            continue
        if ch == "{":
            i = find_matching_brace(text, i) + 1
            continue
        if ch == "<":
            depth += 1
        elif ch == ">":
            depth -= 1
        i += 1
    return i


def _skip_ws(text: str, pos: int) -> int:
    n = len(text)
    while pos < n and text[pos].isspace():
        pos += 1
    return pos


def _impl_bodies_for_type(cleaned: str, type_name: str) -> list[str]:
    """Extract bodies of inherent impl blocks targeting `type_name`."""
    bodies: list[str] = []
    n = len(cleaned)
    type_pat = re.compile(rf"{re.escape(type_name)}\b")

    for match in re.finditer(r"\bimpl\b", cleaned):
        pos = _skip_ws(cleaned, match.end())
        if pos < n and cleaned[pos] == "<":
            pos = skip_generic_angles(cleaned, pos)
            pos = _skip_ws(cleaned, pos)

        type_match = type_pat.match(cleaned, pos)
        if type_match is None:
            continue
        pos = _skip_ws(cleaned, type_match.end())

        if pos < n and cleaned[pos] == "<":
            pos = skip_generic_angles(cleaned, pos)
            pos = _skip_ws(cleaned, pos)

        if re.match(r"uses\b", cleaned[pos:]):
            pos = _skip_ws(cleaned, pos + 4)
            if pos < n and cleaned[pos] == "[":
                pos = skip_balanced(cleaned, pos, "[", "]")
                pos = _skip_ws(cleaned, pos)

        if re.match(r"where\b", cleaned[pos:]):
            pos += 5
            while pos < n and cleaned[pos] not in ("{", ";"):
                ch = cleaned[pos]
                if ch == "<":
                    pos = skip_generic_angles(cleaned, pos)
                elif ch == "(":
                    pos = skip_balanced(cleaned, pos, "(", ")")
                elif ch == "[":
                    pos = skip_balanced(cleaned, pos, "[", "]")
                else:
                    pos += 1
            if pos >= n or cleaned[pos] != "{":
                continue

        if pos < n and cleaned[pos] == "{":
            close_idx = find_matching_brace(cleaned, pos)
            bodies.append(cleaned[pos + 1 : close_idx])

    return bodies


def parse_cap_aliases(cleaned: str) -> dict[str, list[str]]:
    """Parse `[pub] cap <Alias> = [CapA, CapB]` declarations from stripped source."""
    aliases: dict[str, list[str]] = {}
    for match in re.finditer(
        r"\b(?:pub\s+)?cap\s+([A-Za-z_]\w*)\s*=\s*\[([^\]]*)\]",
        cleaned,
    ):
        alias = match.group(1)
        members = [c.strip() for c in match.group(2).split(",") if c.strip()]
        aliases[alias] = members
    return aliases


def expand_cap_names(
    names: list[str] | set[str],
    aliases: dict[str, list[str]],
) -> set[str]:
    """Transitively expand capability alias names with a cycle guard."""
    expanded: set[str] = set()
    stack = list(names)
    visited_aliases: set[str] = set()
    while stack:
        cap = stack.pop()
        expanded.add(cap)
        if cap in aliases and cap not in visited_aliases:
            visited_aliases.add(cap)
            stack.extend(aliases[cap])
    return expanded


def _used_capabilities(cleaned: str) -> set[str]:
    """Collect all capability identifiers in `uses [...]` clauses, expanding cap aliases."""
    aliases = parse_cap_aliases(cleaned)
    raw_caps: list[str] = []
    for match in re.finditer(r"\buses\s*\[([^\]]*)\]", cleaned):
        for raw_cap in match.group(1).split(","):
            cap = raw_cap.strip()
            if cap:
                raw_caps.append(cap)
    return expand_cap_names(raw_caps, aliases)


def check_compliance(source: str, lang: str, compliance: dict) -> list[str]:
    """Verify structural contract requirements on comment/string-stripped source."""
    cleaned = strip_comments_and_strings(source)
    errors: list[str] = []

    for type_name in compliance.get("required_types", []):
        if lang == "faro":
            pat = rf"\bpub\s+(?:view\s+|unique\s+)?(?:struct|enum)\s+{re.escape(type_name)}\b"
        else:
            pat = rf"\bpub\s+(?:struct|enum)\s+{re.escape(type_name)}\b"
        if not re.search(pat, cleaned):
            errors.append(f"Missing required pub type: {type_name}")

    top_level = _top_level_code(cleaned)
    for fn_spec in compliance.get("required_fns", []):
        if "." in fn_spec:
            type_name, method_name = fn_spec.split(".", 1)
            bodies = _impl_bodies_for_type(cleaned, type_name)
            found = any(
                re.search(rf"\bpub\s+(?:async\s+)?fn\s+{re.escape(method_name)}\b", body)
                for body in bodies
            )
            if not found:
                errors.append(f"Missing required pub method: {fn_spec}")
        elif "::" in fn_spec:
            type_name, method_name = fn_spec.split("::", 1)
            bodies = _impl_bodies_for_type(cleaned, type_name)
            found = any(
                re.search(rf"\bpub\s+(?:async\s+)?(?:unsafe\s+)?fn\s+{re.escape(method_name)}\b", body)
                for body in bodies
            )
            if not found:
                errors.append(f"Missing required pub method: {fn_spec}")
        else:
            pat = rf"\bpub\s+(?:async\s+)?fn\s+{re.escape(fn_spec)}\b"
            if not re.search(pat, top_level):
                errors.append(f"Missing required pub fn: {fn_spec}")

    if lang == "faro" and compliance.get("require_view_struct"):
        if not re.search(r"\bpub\s+view\s+struct\b", cleaned):
            errors.append("Missing required `pub view struct` declaration")

    forbid_caps = compliance.get("forbid_caps", [])
    if lang == "faro" and forbid_caps:
        used_caps = _used_capabilities(cleaned)
        for cap in forbid_caps:
            if cap in used_caps:
                errors.append(f"Forbidden capability `{cap}` used in `uses [...]` clause")

    if compliance.get("forbid_unsafe") and re.search(r"\bunsafe\b", cleaned):
        errors.append("Forbidden `unsafe` keyword found")

    if lang == "rust" and compliance.get("forbid_alloc"):
        alloc_checks = [
            (
                r"\b(?:Vec|String|Box|Rc|Arc)\b",
                "heap-allocated type (`Vec`/`String`/`Box`/`Rc`/`Arc`)",
            ),
            (r"\b(?:vec|format)\s*!", "allocating macro (`vec!`/`format!`)"),
            (
                r"\.\s*(?:to_string|to_owned|clone)\s*\(",
                "allocating method (`.to_string()`/`.to_owned()`/`.clone()`)",
            ),
        ]
        for pat, desc in alloc_checks:
            if re.search(pat, cleaned):
                errors.append(
                    f"Forbidden allocation construct in zero-alloc Rust solution: {desc}"
                )

    return errors


def ensure_faro_binary(repo_root: Path) -> Path:
    """Locate target/debug/faro, building `faro-cli` with cargo if absent."""
    bin_path = repo_root / "target" / "debug" / "faro"
    if bin_path.is_file() and os.access(bin_path, os.X_OK):
        return bin_path
    subprocess.run(
        ["cargo", "build", "--locked", "-p", "faro-cli"],
        cwd=repo_root,
        check=True,
    )
    if not bin_path.is_file():
        raise FileNotFoundError(f"Expected built binary at {bin_path}")
    return bin_path


def _combine_feedback(compiler_text: str, compliance_errors: list[str]) -> str:
    parts: list[str] = []
    if compiler_text.strip():
        parts.append(compiler_text.strip())
    if compliance_errors:
        bullets = "\n".join(f"- {err}" for err in compliance_errors)
        parts.append(f"Compliance errors:\n{bullets}")
    return "\n\n".join(parts)


def check_faro_source(
    source: str,
    problem: dict,
    faro_bin: Path,
    filename: str = "solution.faro",
) -> CheckOutcome:
    """Run `faro check --json` and structural compliance checks on a Faro solution."""
    with tempfile.TemporaryDirectory() as tmp:
        tmp_file = Path(tmp) / filename
        tmp_file.write_text(source, encoding="utf-8")

        t0 = time.monotonic()
        proc = subprocess.run(
            [str(faro_bin), "check", "--json", str(tmp_file)],
            capture_output=True,
            text=True,
        )
        wall_ms = int((time.monotonic() - t0) * 1000)

    stdout = proc.stdout.strip()
    stderr = proc.stderr.strip()
    compiler_ok = False
    elapsed_ms = wall_ms
    diagnostics: list[dict] = []

    if stdout:
        try:
            payload = json.loads(stdout)
            if not isinstance(payload, dict):
                raise ValueError(f"Expected JSON object, got {type(payload).__name__}")
            compiler_ok = bool(payload.get("ok", False)) and proc.returncode == 0
            elapsed_ms = int(payload.get("elapsed_ms", wall_ms))
            raw_diags = payload.get("diagnostics", [])
            if isinstance(raw_diags, list):
                diagnostics = raw_diags
        except (json.JSONDecodeError, ValueError, TypeError) as exc:
            compiler_ok = False
            diagnostics = [
                {
                    "code": "E_INTERNAL_JSON",
                    "severity": "error",
                    "message": f"Invalid JSON from faro check ({exc}): {stdout}",
                }
            ]
    else:
        diagnostics = [
            {
                "code": "E_PROCESS_FAIL",
                "severity": "error",
                "message": stderr or f"faro check exited with status {proc.returncode}",
            }
        ]

    compliance_errors = check_compliance(source, "faro", problem.get("faro_compliance", {}))
    ok = compiler_ok and (len(compliance_errors) == 0)
    if compiler_ok and compliance_errors:
        compiler_text = ""
    else:
        compiler_text = stdout or stderr
    raw_feedback = _combine_feedback(compiler_text, compliance_errors)

    return CheckOutcome(
        ok=ok,
        elapsed_ms=elapsed_ms,
        compiler_ok=compiler_ok,
        compliance_errors=compliance_errors,
        diagnostics=diagnostics,
        raw_feedback=raw_feedback,
    )


def check_rust_source(
    source: str,
    problem: dict,
    baseline_dir: Path,
    target_dir: Path | None = None,
    deny_warnings: bool = False,
) -> CheckOutcome:
    """Run `cargo check --message-format=json --offline` against a temp copy of rust_baseline."""
    resolved_target = (
        target_dir
        if target_dir is not None
        else Path(tempfile.gettempdir()) / "faro_phase0a_rust_target"
    )
    resolved_target.mkdir(parents=True, exist_ok=True)

    with tempfile.TemporaryDirectory() as tmp:
        tmp_dir = Path(tmp)
        shutil.copy2(baseline_dir / "Cargo.toml", tmp_dir / "Cargo.toml")
        shutil.copy2(baseline_dir / "Cargo.lock", tmp_dir / "Cargo.lock")
        src_dir = tmp_dir / "src"
        src_dir.mkdir(parents=True, exist_ok=True)

        lib_text = (baseline_dir / "src" / "lib.rs").read_text(encoding="utf-8")
        if not lib_text.endswith("\n"):
            lib_text += "\n"
        lib_text += "extern crate self as faro_rust_baseline;\npub mod solution;\n"
        (src_dir / "lib.rs").write_text(lib_text, encoding="utf-8")
        (src_dir / "solution.rs").write_text(source, encoding="utf-8")

        env = os.environ.copy()
        env.pop("RUSTFLAGS", None)
        env.pop("CARGO_ENCODED_RUSTFLAGS", None)
        env["CARGO_TARGET_DIR"] = str(resolved_target)
        if deny_warnings:
            env["RUSTFLAGS"] = "-D warnings"

        t0 = time.monotonic()
        proc = subprocess.run(
            ["cargo", "check", "--message-format=json", "--offline"],
            cwd=tmp_dir,
            env=env,
            capture_output=True,
            text=True,
        )
        elapsed_ms = int((time.monotonic() - t0) * 1000)

    diagnostics: list[dict] = []
    accepted_levels = {"error", "warning"} if deny_warnings else {"error"}

    for line in proc.stdout.splitlines():
        line = line.strip()
        if not line:
            continue
        try:
            obj = json.loads(line)
        except json.JSONDecodeError:
            continue
        if obj.get("reason") != "compiler-message":
            continue
        msg = obj.get("message")
        if not isinstance(msg, dict):
            continue
        level = msg.get("level")
        if level not in accepted_levels:
            continue
        code_obj = msg.get("code")
        code = code_obj.get("code") if isinstance(code_obj, dict) else None
        diagnostics.append(
            {
                "code": code,
                "severity": level,
                "message": msg.get("message", ""),
                "rendered": msg.get("rendered", ""),
            }
        )

    if proc.returncode != 0 and len(diagnostics) == 0:
        diagnostics.append(
            {
                "code": "E_PROCESS_FAIL",
                "severity": "error",
                "message": proc.stderr.strip() or f"cargo check exited with status {proc.returncode}",
                "rendered": proc.stderr.strip(),
            }
        )

    compiler_ok = proc.returncode == 0 and len(diagnostics) == 0
    rendered_parts = [d["rendered"].rstrip() for d in diagnostics if d.get("rendered")]
    compiler_text = "\n".join(rendered_parts)
    if not compiler_text and not compiler_ok:
        compiler_text = proc.stderr.strip()

    compliance_errors = check_compliance(source, "rust", problem.get("rust_compliance", {}))
    ok = compiler_ok and (len(compliance_errors) == 0)
    raw_feedback = _combine_feedback(compiler_text, compliance_errors)

    return CheckOutcome(
        ok=ok,
        elapsed_ms=elapsed_ms,
        compiler_ok=compiler_ok,
        compliance_errors=compliance_errors,
        diagnostics=diagnostics,
        raw_feedback=raw_feedback,
    )

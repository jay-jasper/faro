#!/usr/bin/env python3
"""Lexer (per spec/grammar/lexer_spec.md) and table-driven LL(1) smoke parser."""

from __future__ import annotations

import argparse
import re
import sys
from dataclasses import dataclass
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import ll1_check

KEYWORDS: frozenset[str] = frozenset(
    {
        "mod", "pub", "use", "fn", "struct", "enum", "trait", "impl",
        "type", "const", "static", "extern", "cap",
        "let", "mut", "self", "inout", "take", "unique", "view", "unsafe",
        "if", "else", "match", "for", "in", "while", "return", "break",
        "continue", "fail", "await",
        "uses", "with", "contract", "require", "ensure", "onfail",
        "invariant", "decreases", "comptime",
    }
)

BOOL_LITERALS: frozenset[str] = frozenset({"true", "false"})

STMT_END_TOKENS: frozenset[str] = frozenset(
    {
        "IDENT", "INT_LIT", "FLOAT_LIT", "STRING_LIT", "CHAR_LIT",
        "'true'", "'false'", "'self'", "')'", "']'", "'}'", "'?'",
        "'break'", "'continue'", "'return'", "'await'", "'>'",
    }
)

CONTINUATION_TOKENS: frozenset[str] = frozenset(
    {"'else'", "'contract'", "'uses'", "'invariant'", "'decreases'", "'{'", "'.'", "SEMI", "EOF"}
)

_MULTI_OPS = ("->", "=>", "..", "||", "&&", "==", "!=", "<=", ">=", "<<", ">>")
_SINGLE_OPS = set("(){}[],:.@?=+-*/%!&|^<>")

_HEX_RE = re.compile(r"0[xX][0-9a-fA-F_]+")
_BIN_RE = re.compile(r"0[bB][01_]+")
_OCT_RE = re.compile(r"0[oO][0-7_]+")
_FLOAT_RE = re.compile(r"[0-9][0-9_]*\.[0-9][0-9_]*(?:[eE][+-]?[0-9_]+)?")
_INT_RE = re.compile(r"[0-9][0-9_]*")
_IDENT_RE = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
_STR_RE = re.compile(r'"(?:[^"\\\n]|\\.)*"')
_CHAR_RE = re.compile(r"'(?:[^'\\\n]|\\.)'")


@dataclass(frozen=True)
class Token:
    kind: str
    lexeme: str
    line: int
    col: int


class ParseError(Exception):
    pass


def _raw_tokenize(source: str, filename: str = "<input>") -> list[Token]:
    tokens: list[Token] = []
    i = 0
    n = len(source)
    line = 1
    col = 1

    while i < n:
        ch = source[i]
        if ch in (" ", "\t", "\r"):
            i += 1
            col += 1
            continue
        if ch == "\n":
            tokens.append(Token("NEWLINE", "\n", line, col))
            i += 1
            line += 1
            col = 1
            continue
        if source.startswith("//", i):
            while i < n and source[i] != "\n":
                i += 1
                col += 1
            continue
        if source.startswith("/*", i):
            start_line, start_col = line, col
            depth = 1
            i += 2
            col += 2
            while i < n and depth > 0:
                if source.startswith("/*", i):
                    depth += 1
                    i += 2
                    col += 2
                elif source.startswith("*/", i):
                    depth -= 1
                    i += 2
                    col += 2
                elif source[i] == "\n":
                    i += 1
                    line += 1
                    col = 1
                else:
                    i += 1
                    col += 1
            if depth != 0:
                raise ParseError(f"{filename}:{start_line}:{start_col}: Unterminated block comment")
            continue

        if ch == ";":
            tokens.append(Token("SEMI", ";", line, col))
            i += 1
            col += 1
            continue

        if ch == '"':
            m = _STR_RE.match(source, i)
            if not m:
                raise ParseError(f"{filename}:{line}:{col}: Unterminated string literal")
            lex = m.group()
            tokens.append(Token("STRING_LIT", lex, line, col))
            i = m.end()
            col += len(lex)
            continue

        if ch == "'":
            m = _CHAR_RE.match(source, i)
            if not m:
                raise ParseError(f"{filename}:{line}:{col}: Invalid char literal or Rust lifetime")
            lex = m.group()
            tokens.append(Token("CHAR_LIT", lex, line, col))
            i = m.end()
            col += len(lex)
            continue

        if ch.isdigit():
            for regex, kind in (
                (_HEX_RE, "INT_LIT"),
                (_BIN_RE, "INT_LIT"),
                (_OCT_RE, "INT_LIT"),
                (_FLOAT_RE, "FLOAT_LIT"),
                (_INT_RE, "INT_LIT"),
            ):
                m = regex.match(source, i)
                if m:
                    lex = m.group()
                    tokens.append(Token(kind, lex, line, col))
                    i = m.end()
                    col += len(lex)
                    break
            continue

        if ch.isalpha() or ch == "_":
            m = _IDENT_RE.match(source, i)
            assert m is not None
            lex = m.group()
            if lex in KEYWORDS or lex in BOOL_LITERALS:
                tokens.append(Token(f"'{lex}'", lex, line, col))
            else:
                tokens.append(Token("IDENT", lex, line, col))
            i = m.end()
            col += len(lex)
            continue

        matched_op = None
        for op in _MULTI_OPS:
            if source.startswith(op, i):
                matched_op = op
                break
        if matched_op:
            tokens.append(Token(f"'{matched_op}'", matched_op, line, col))
            i += len(matched_op)
            col += len(matched_op)
            continue

        if ch in _SINGLE_OPS:
            tokens.append(Token(f"'{ch}'", ch, line, col))
            i += 1
            col += 1
            continue

        raise ParseError(f"{filename}:{line}:{col}: Unexpected character {ch!r}")

    tokens.append(Token(ll1_check.EOF, "", line, col))
    return tokens


def tokenize(source: str, filename: str = "<input>") -> list[Token]:
    raw = _raw_tokenize(source, filename)
    out: list[Token] = []
    delim_stack: list[str] = []
    matching = {"')'": "'('", "']'": "'['", "'}'": "'{'"}

    idx = 0
    while idx < len(raw):
        tok = raw[idx]
        if tok.kind == "NEWLINE":
            # Look ahead to next non-NEWLINE token
            j = idx + 1
            while j < len(raw) and raw[j].kind == "NEWLINE":
                j += 1
            next_tok = raw[j]
            can_insert = (
                (not delim_stack or delim_stack[-1] == "'{'")
                and bool(out)
                and out[-1].kind in STMT_END_TOKENS
                and next_tok.kind not in CONTINUATION_TOKENS
            )
            if can_insert:
                out.append(Token("SEMI", "\\n", tok.line, tok.col))
            idx = j
            continue

        if tok.kind in ("'('", "'['", "'{'"):
            delim_stack.append(tok.kind)
        elif tok.kind in matching and delim_stack and delim_stack[-1] == matching[tok.kind]:
            delim_stack.pop()

        out.append(tok)
        idx += 1

    return out


class LL1SmokeParser:
    def __init__(self, grammar_path: Path):
        self.grammar = ll1_check.parse_grammar(grammar_path.read_text(encoding="utf-8"))
        self.table, conflicts = ll1_check.build_ll1_table(self.grammar)
        if conflicts:
            raise ValueError(f"Grammar {grammar_path} has LL(1) conflicts: {conflicts}")

    def parse(self, source: str, filename: str = "<input>") -> None:
        tokens = tokenize(source, filename)
        stack: list[str] = [ll1_check.EOF, self.grammar.start]
        pos = 0

        while stack:
            top = stack.pop()
            cur = tokens[pos]
            if ll1_check.is_terminal(top):
                if top == "'>'" and cur.kind == "'>>'":
                    tokens[pos : pos + 1] = [
                        Token("'>'", ">", cur.line, cur.col),
                        Token("'>'", ">", cur.line, cur.col + 1),
                    ]
                    cur = tokens[pos]
                if top == cur.kind:
                    pos += 1
                else:
                    raise ParseError(
                        f"{filename}:{cur.line}:{cur.col}: expected {top}, got {cur.kind} ({cur.lexeme!r})"
                    )
            else:
                key = (top, cur.kind)
                if key not in self.table and cur.kind == "'>>'" and (top, "'>'") in self.table:
                    tokens[pos : pos + 1] = [
                        Token("'>'", ">", cur.line, cur.col),
                        Token("'>'", ">", cur.line, cur.col + 1),
                    ]
                    cur = tokens[pos]
                    key = (top, cur.kind)
                if key not in self.table:
                    expected = sorted(tok for (nt, tok) in self.table if nt == top)
                    raise ParseError(
                        f"{filename}:{cur.line}:{cur.col}: unexpected {cur.kind} ({cur.lexeme!r}) "
                        f"in rule '{top}'; expected one of {expected}"
                    )
                for sym in reversed(self.table[key]):
                    stack.append(sym)


def main(argv: list[str] | None = None) -> int:
    repo_root = Path(__file__).resolve().parents[1]
    ap = argparse.ArgumentParser(description="Smoke-parse Faro files using the strict LL(1) grammar table.")
    ap.add_argument("--grammar", type=Path, default=repo_root / "spec" / "grammar" / "faro.ebnf")
    ap.add_argument("paths", nargs="+", type=Path)
    args = ap.parse_args(argv)

    parser = LL1SmokeParser(args.grammar)
    files: list[Path] = []
    for p in args.paths:
        if p.is_dir():
            files.extend(sorted(p.rglob("*.faro")))
        else:
            files.append(p)

    failed = 0
    for f in files:
        try:
            parser.parse(f.read_text(encoding="utf-8"), str(f))
            print(f"OK   {f}")
        except ParseError as exc:
            print(f"FAIL {exc}", file=sys.stderr)
            failed += 1
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())

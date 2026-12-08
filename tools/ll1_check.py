#!/usr/bin/env python3
"""Strict LL(1) grammar verifier and parse-table builder for Faro BNF."""

from __future__ import annotations

import argparse
import json
import re
import sys
from dataclasses import dataclass
from pathlib import Path

EPSILON = "EMPTY"
EOF = "EOF"

_TOKEN_RE = re.compile(
    r"""
    (?P<COMMENT>\#[^\n]*)
  | (?P<WS>\s+)
  | (?P<QUOTED>'(?:\\.|[^'\\])+')
  | (?P<EQ>=)
  | (?P<PIPE>\|)
  | (?P<END>;)
  | (?P<IDENT>[A-Za-z_][A-Za-z0-9_]*)
    """,
    re.VERBOSE,
)


@dataclass(frozen=True)
class Grammar:
    start: str
    rules: dict[str, list[list[str]]]
    terminals: set[str]
    nonterminals: set[str]


def is_terminal(sym: str) -> bool:
    if sym == EPSILON or sym == EOF:
        return True
    if sym.startswith("'") and sym.endswith("'"):
        return True
    return sym.isupper()


def _tokenize_bnf(text: str) -> list[tuple[str, str, int]]:
    tokens: list[tuple[str, str, int]] = []
    pos = 0
    line = 1
    while pos < len(text):
        m = _TOKEN_RE.match(text, pos)
        if not m:
            snippet = text[pos : pos + 20].replace("\n", "\\n")
            raise ValueError(f"BNF syntax error at line {line}: unexpected {snippet!r}")
        kind = m.lastgroup
        val = m.group()
        if kind not in ("COMMENT", "WS"):
            assert kind is not None
            tokens.append((kind, val, line))
        line += val.count("\n")
        pos = m.end()
    return tokens


def parse_grammar(text: str) -> Grammar:
    tokens = _tokenize_bnf(text)
    idx = 0
    rules: dict[str, list[list[str]]] = {}
    start: str | None = None

    while idx < len(tokens):
        kind, lhs, line = tokens[idx]
        if kind != "IDENT" or is_terminal(lhs):
            raise ValueError(f"Line {line}: expected lowercase nonterminal on LHS, got {lhs!r}")
        if lhs in rules:
            raise ValueError(f"Line {line}: duplicate rule definition for {lhs!r}")
        if start is None:
            start = lhs
        idx += 1
        if idx >= len(tokens) or tokens[idx][0] != "EQ":
            raise ValueError(f"Line {line}: expected '=' after {lhs!r}")
        idx += 1

        alts: list[list[str]] = []
        current: list[str] = []
        while idx < len(tokens) and tokens[idx][0] != "END":
            tk, tv, tl = tokens[idx]
            if tk == "PIPE":
                if not current:
                    raise ValueError(f"Line {tl}: empty alternative in rule {lhs!r} (use EMPTY)")
                alts.append([] if current == [EPSILON] else current)
                current = []
            elif tk in ("IDENT", "QUOTED"):
                if (tv == EPSILON and current) or current == [EPSILON]:
                    raise ValueError(f"Line {tl}: EMPTY must appear alone in alternative of {lhs!r}")
                current.append(tv)
            else:
                raise ValueError(f"Line {tl}: unexpected token {tv!r} in rule {lhs!r}")
            idx += 1

        if idx >= len(tokens) or tokens[idx][0] != "END":
            raise ValueError(f"Line {line}: missing ';' terminating rule {lhs!r}")
        idx += 1

        if not current:
            raise ValueError(f"Line {line}: empty alternative in rule {lhs!r} (use EMPTY)")
        alts.append([] if current == [EPSILON] else current)
        rules[lhs] = alts

    if start is None:
        raise ValueError("Empty grammar")

    nonterminals = set(rules.keys())
    terminals: set[str] = set()
    undefined: set[str] = set()
    for lhs, alts in rules.items():
        for alt in alts:
            for sym in alt:
                if is_terminal(sym):
                    terminals.add(sym)
                elif sym not in nonterminals:
                    undefined.add(sym)

    if undefined:
        raise ValueError(f"Undefined nonterminals: {', '.join(sorted(undefined))}")

    return Grammar(start=start, rules=rules, terminals=terminals, nonterminals=nonterminals)


def first_of_seq(seq: list[str], first: dict[str, set[str]]) -> set[str]:
    result: set[str] = set()
    for sym in seq:
        if is_terminal(sym):
            result.add(sym)
            return result
        sym_first = first[sym]
        result.update(sym_first - {EPSILON})
        if EPSILON not in sym_first:
            return result
    result.add(EPSILON)
    return result


def compute_first(grammar: Grammar) -> dict[str, set[str]]:
    first: dict[str, set[str]] = {nt: set() for nt in grammar.nonterminals}
    changed = True
    while changed:
        changed = False
        for nt, alts in grammar.rules.items():
            for alt in alts:
                seq_first = first_of_seq(alt, first)
                before = len(first[nt])
                first[nt].update(seq_first)
                if len(first[nt]) != before:
                    changed = True
    return first


def compute_follow(grammar: Grammar, first: dict[str, set[str]]) -> dict[str, set[str]]:
    follow: dict[str, set[str]] = {nt: set() for nt in grammar.nonterminals}
    follow[grammar.start].add(EOF)
    changed = True
    while changed:
        changed = False
        for nt, alts in grammar.rules.items():
            for alt in alts:
                for i, sym in enumerate(alt):
                    if is_terminal(sym):
                        continue
                    trailer = first_of_seq(alt[i + 1 :], first)
                    before = len(follow[sym])
                    follow[sym].update(trailer - {EPSILON})
                    if EPSILON in trailer:
                        follow[sym].update(follow[nt])
                    if len(follow[sym]) != before:
                        changed = True
    return follow


def _fmt_prod(nt: str, alt: list[str]) -> str:
    rhs = " ".join(alt) if alt else EPSILON
    return f"{nt} -> {rhs}"


def build_ll1_table(
    grammar: Grammar,
) -> tuple[dict[tuple[str, str], list[str]], list[str]]:
    first = compute_first(grammar)
    follow = compute_follow(grammar, first)
    table: dict[tuple[str, str], list[str]] = {}
    origin: dict[tuple[str, str], tuple[list[str], str]] = {}
    conflicts: list[str] = []

    for nt, alts in grammar.rules.items():
        for alt in alts:
            seq_first = first_of_seq(alt, first)
            for term in sorted(seq_first - {EPSILON}):
                key = (nt, term)
                if key in table:
                    prev_alt, prev_kind = origin[key]
                    kind = "FIRST/FIRST" if prev_kind == "FIRST" else "FIRST/FOLLOW"
                    conflicts.append(
                        f"{kind} conflict in {nt} on {term}: "
                        f"[{_fmt_prod(nt, prev_alt)}] vs [{_fmt_prod(nt, alt)}]"
                    )
                else:
                    table[key] = alt
                    origin[key] = (alt, "FIRST")

            if EPSILON in seq_first:
                for term in sorted(follow[nt]):
                    key = (nt, term)
                    if key in table:
                        prev_alt, prev_kind = origin[key]
                        kind = "FOLLOW/FOLLOW" if prev_kind == "FOLLOW" else "FIRST/FOLLOW"
                        conflicts.append(
                            f"{kind} conflict in {nt} on {term}: "
                            f"[{_fmt_prod(nt, prev_alt)}] vs [{_fmt_prod(nt, alt)}]"
                        )
                    else:
                        table[key] = alt
                        origin[key] = (alt, "FOLLOW")

    # Detect direct and indirect left recursion via leftmost-derivation graph
    left_edges: dict[str, set[str]] = {nt: set() for nt in grammar.nonterminals}
    for nt, alts in grammar.rules.items():
        for alt in alts:
            for sym in alt:
                if is_terminal(sym):
                    break
                left_edges[nt].add(sym)
                if EPSILON not in first[sym]:
                    break

    state: dict[str, int] = {nt: 0 for nt in grammar.nonterminals}
    path: list[str] = []

    def _dfs_left(u: str) -> None:
        state[u] = 1
        path.append(u)
        for v in sorted(left_edges[u]):
            if state[v] == 1:
                cycle = path[path.index(v) :] + [v]
                conflicts.append(f"Left recursion detected: {' -> '.join(cycle)}")
            elif state[v] == 0:
                _dfs_left(v)
        path.pop()
        state[u] = 2

    for nt in sorted(grammar.nonterminals):
        if state[nt] == 0:
            _dfs_left(nt)

    # Check unreachable nonterminals
    reachable: set[str] = {grammar.start}
    work = [grammar.start]
    while work:
        cur = work.pop()
        for alt in grammar.rules[cur]:
            for sym in alt:
                if not is_terminal(sym) and sym not in reachable:
                    reachable.add(sym)
                    work.append(sym)
    unreachable = sorted(grammar.nonterminals - reachable)
    for nt in unreachable:
        conflicts.append(f"Unreachable nonterminal: {nt}")

    # Check reachable unproductive nonterminals (empty FIRST set)
    for nt in sorted(reachable):
        if not first[nt]:
            conflicts.append(f"Unproductive nonterminal: {nt}")

    return table, conflicts


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="Verify strict LL(1) compliance of a Faro BNF grammar.")
    ap.add_argument("grammar", type=Path, help="Path to .ebnf file")
    ap.add_argument("--dump-table", action="store_true", help="Print parse table as JSON")
    args = ap.parse_args(argv)

    try:
        g = parse_grammar(args.grammar.read_text(encoding="utf-8"))
    except (ValueError, OSError) as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 1

    table, conflicts = build_ll1_table(g)
    if conflicts:
        print(f"FAIL: {len(conflicts)} conflict(s) in {args.grammar}:", file=sys.stderr)
        for c in conflicts:
            print(f"  - {c}", file=sys.stderr)
        return 1

    if args.dump_table:
        out = {f"{nt} :: {tok}": alt for (nt, tok), alt in sorted(table.items())}
        print(json.dumps(out, indent=2))
    else:
        print(
            f"OK: {args.grammar} is strictly LL(1) "
            f"({len(g.nonterminals)} nonterminals, {len(g.terminals)} terminals, "
            f"{len(table)} table entries, 0 conflicts)"
        )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

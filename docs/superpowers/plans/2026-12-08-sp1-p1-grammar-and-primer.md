# Faro SP1 Plan 1: Grammar, LL(1) Verifier, Phase 0a Std Stub & AI Primer Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Lock Faro v0.2's complete LL(1) grammar, verify zero LL(1) conflicts and 100% parse coverage on all spec examples via a table-driven parser, freeze the Phase 0a minimal standard library prelude stub, and produce the token-budgeted `ai-primer.md` + `ai-std-card.md` for Phase 0a.

**Architecture:** All grammar, lexer, std-stub, and primer artifacts live under `spec/` as the single source of truth shared by Plan 2–4 (the Rust `faroc` frontend) and Plan 5 (the Phase 0a benchmark suite). Verification tools live under `tools/` using zero-dependency Python 3 (`python3 >= 3.10`, stdlib only) so CI and implementers can validate LL(1) tables, parse every `.faro` corpus file and embedded primer snippet, and enforce token budgets deterministically before writing Rust code.

**Tech Stack:** Python 3 (stdlib only: `unittest`, `re`, `pathlib`, `dataclasses`, `json`), Markdown, Pure BNF/EBNF (`spec/grammar/faro.ebnf`), Faro source snippets (`spec/examples/*.faro`, `spec/std/phase0a_prelude.faro`).

## Global Constraints

- Exact reserved keyword count: **41** (`mod`, `pub`, `use`, `fn`, `struct`, `enum`, `trait`, `impl`, `type`, `const`, `static`, `extern`, `cap`, `let`, `mut`, `self`, `inout`, `take`, `unique`, `view`, `unsafe`, `if`, `else`, `match`, `for`, `in`, `while`, `return`, `break`, `continue`, `fail`, `await`, `uses`, `with`, `contract`, `require`, `ensure`, `onfail`, `invariant`, `decreases`, `comptime`).
- No `async` keyword (`uses [Async]` + postfix `.await`); no brace struct literals (`Foo(a: 1)`); no explicit generic arguments in expressions (`let v: Vec<u8> = Vec.new()`); no macros; no operator overloading.
- Call-site argument annotations: `inout` is required at call sites; `take` is **never** written at call sites (unified across spec §3.5, §4.2, §4.3, §4.6, §7.4, §9.1).
- Closed attribute set: `@packed`, `@align(N)`, `@repr(C)`, `@section("name")`, `@export("C")`, `@interrupt`, `@panic_handler`, `@verify`, `@test`.
- `spec/ai-primer.md` core token budget: **≤ 6,000 tokens** (target ≤ 4,500 tokens), covering syntax, value forms, copy/move rules, parameter conventions, view rules, `unique` linearity, capabilities, error sets, contracts, and the Rust "false friends" table; stdlib APIs live separately in `spec/ai-std-card.md` (≤ 1,500 tokens).
- Every Faro code block in `spec/examples/valid/`, `spec/std/phase0a_prelude.faro`, and `spec/ai-primer.md` must parse cleanly under the LL(1) table built from `spec/grammar/faro.ebnf`.

---

## File Structure

```text
docs/superpowers/specs/
  2026-12-08-faro-language-design.md   # Modify: reconcile call-site `take`, `..`, `[v; N]`, `@repr(C)`, newline SEMI
spec/
  grammar/
    lexer_spec.md                      # Create: formal token table, 41 keywords, delimiter-stack newline SEMI rules
    faro.ebnf                          # Create: complete strict LL(1) BNF grammar for Faro v0.2
  examples/
    valid/
      01_ledger_contract.faro          # Create: §3.6 debit/Account contract example
      02_view_lexer.faro               # Create: §4.4 zero-alloc Lexer/Word example
      03_capabilities_with.faro        # Create: §5.1–§5.5 cap/impl/with/poly/alias example
      04_concurrency_scope.faro        # Create: §7.2–§7.4 task.scope / io_uring ownership transfer
      05_systems_static_ffi.faro       # Create: §8.1–§8.5 static/Atomic/extern/interrupt/panic_handler
      06_kernel_uart.faro              # Create: §9.1 ns16550 bare-metal driver + kmain
      07_service_order_test.faro       # Create: §9.2 create_order + @test
      08_ui_counter_view.faro          # Create: §9.3 counter_view + Signal
      09_verify_find.faro              # Create: §9.4 @verify find with forall/invariant/decreases
      10_grammar_edge_cases.faro       # Create: use-lists, mod, traits, generics, repeat arrays, semicolons, match arms
    invalid/
      01_rust_ref_borrow.faro          # Create: `&x` / `&mut x` (must fail syntax check)
      02_rust_brace_struct.faro        # Create: `Foo { a: 1 }` (must fail syntax check)
      03_rust_turbofish.faro           # Create: `Vec::<u8>::new()` (must fail syntax check)
      04_rust_async_fn.faro            # Create: `async fn foo()` (must fail syntax check)
  std/
    phase0a_prelude.faro               # Create: frozen Phase 0a core built-in & stdlib declaration stub
  ai-primer.md                         # Create: Faro AI core handbook (≤ 6,000 tokens, target ≤ 4,500)
  ai-std-card.md                       # Create: compact Phase 0a stdlib reference card (≤ 1,500 tokens)
tools/
  ll1_check.py                         # Create: BNF parser, FIRST/FOLLOW/LL(1) table builder & conflict checker
  grammar_parse_smoke.py               # Create: lexer (per lexer_spec.md) + table-driven LL(1) predictive parser
  check_primer_budget.py               # Create: primer token budget, 41-keyword coverage & embedded-code parse verifier
  tests/
    test_ll1_check.py                  # Create: unit tests for LL(1) conflict detection and `spec/grammar/faro.ebnf`
    test_grammar_smoke.py              # Create: unit tests for lexer SEMI insertion & golden valid/invalid corpus
    test_primer_budget.py              # Create: unit tests for primer budget, keyword coverage & snippet parsing
```

---

### Task 1: Reconcile v0.2 Spec Grammar Inconsistencies

**Files:**
- Modify: `docs/superpowers/specs/2026-12-08-faro-language-design.md:187-228`
- Modify: `docs/superpowers/specs/2026-12-08-faro-language-design.md:408-411`
- Modify: `docs/superpowers/specs/2026-12-08-faro-language-design.md:609-611`

**Interfaces:**
- Consumes: `docs/superpowers/specs/2026-12-08-faro-language-design.md` (v0.2)
- Produces: Internally consistent v0.2 spec aligned with `spec/grammar/faro.ebnf` (call-site `take` removed; `@repr(C)` ident arg, `..` range operator, `[v; N]` repeat array, `fn` return-type grouping, and newline statement termination noted).

- [ ] **Step 1: Verify the three inconsistent lines in the spec**

Run: `grep -n "take s\|take buf\|attr        =" docs/superpowers/specs/2026-12-08-faro-language-design.md`
Expected:
```text
187:attr        = "@" IDENT [ "(" literal { "," literal } ")" ] ;
409:- `Shared.update(take s, |inout v| ...)`：引用计数为 1 时原地修改（FBIP），否则复制一份再修改（需 `Alloc`）。由于 `s` 已被移入，闭包内无法引用它自身，因此不会造成环。
610:- 完成式 I/O（`io_uring`）的缓冲区**必须以 `take` 移交所有权**，完成时再归还：`let (n, buf) = Net.read(sock, take buf).await?`。取消时缓冲区仍归运行时所有，直到内核完成该操作后才丢弃。借用式缓冲区不允许用于完成式 I/O。
```

- [ ] **Step 2: Apply the targeted spec edits**

Edit `docs/superpowers/specs/2026-12-08-faro-language-design.md`:
1. In §3.5 (`attr` and explanatory note at line 187 & line 226–228):
   - Change:
     ```ebnf
     attr        = "@" IDENT [ "(" literal { "," literal } ")" ] ;
     ```
     to:
     ```ebnf
     attr        = "@" IDENT [ "(" ( literal | IDENT ) { "," ( literal | IDENT ) } ")" ] ;
     ```
   - Change line 226–228:
     ```markdown
     未展开的非终结符（`pattern`、`arm`、`block`、`literal`、`path`、`type_path`、`bound`、`enum_decl` 等）见完整 EBNF。

     要点：结构体构造是普通调用；`.await` 是后缀，`f().await?` 的结合顺序唯一；`while expr {` 中，完整表达式之后的 `{` 不可能延续表达式；`||` 在前缀位置是零参闭包，在中缀位置是逻辑或。
     ```
     to:
     ```markdown
     未展开的非终结符（`pattern`、`arm`、`block`、`literal`、`path`、`type_path`、`bound`、`enum_decl`、`use_decl`、范围运算 `..`、定长重复数组 `[v; N]` 等）以及词法层换行自动语句分隔规则见完整规范 `spec/grammar/faro.ebnf` 与 `spec/grammar/lexer_spec.md`。

     要点：结构体构造是普通调用；`.await` 是后缀，`f().await?` 的结合顺序唯一；`while expr {` 中，完整表达式之后的 `{` 不可能延续表达式；`||` 在前缀位置是零参闭包，在中缀位置是逻辑或；函数返回类型中若直接返回函数类型须用括号包裹 `-> (fn(...) -> T)` 以避免 `!`/`uses` 归属歧义。
     ```
2. In §4.6 (line 409):
   - Change `Shared.update(take s, |inout v| ...)` to `Shared.update(s, |inout v| ...)` (the `take` mode is declared on `Shared.update`'s parameter signature per §4.2/§4.3).
3. In §7.4 (line 610):
   - Change `let (n, buf) = Net.read(sock, take buf).await?` to `let (n, buf) = Net.read(sock, buf).await?` (the `take` mode is declared on `Net.read`'s buffer parameter per §4.2/§4.3).

- [ ] **Step 3: Verify no call-site `take` remains in examples**

Run: `grep -n "take s\|take buf" docs/superpowers/specs/2026-12-08-faro-language-design.md`
Expected: No output (exit code 1).

- [ ] **Step 4: Commit**

```bash
git add docs/superpowers/specs/2026-12-08-faro-language-design.md
git commit -m "docs(spec): reconcile call-site take and §3.5 grammar notes"
```

---

### Task 2: Build the LL(1) Grammar Verifier (`tools/ll1_check.py`)

**Files:**
- Create: `tools/ll1_check.py`
- Create: `tools/tests/test_ll1_check.py`

**Interfaces:**
- Consumes: A pure BNF grammar file (`<lhs> = <alt1> | <alt2> ;`, `EMPTY` for ε, `'literal'` or `UPPERCASE_TOKEN` for terminals, `lowercase_rule` for nonterminals, `#` line comments).
- Produces: Python module `tools/ll1_check.py` exporting:
  - `Grammar` dataclass (`start: str`, `rules: dict[str, list[list[str]]]`, `terminals: set[str]`, `nonterminals: set[str]`)
  - `parse_grammar(text: str) -> Grammar`
  - `compute_first(grammar: Grammar) -> dict[str, set[str]]`
  - `compute_follow(grammar: Grammar, first: dict[str, set[str]]) -> dict[str, set[str]]`
  - `build_ll1_table(grammar: Grammar) -> tuple[dict[tuple[str, str], list[str]], list[str]]` (returns `(parse_table, conflict_messages)`)
  - CLI: `python3 tools/ll1_check.py <grammar.ebnf> [--dump-table]` exiting `0` iff 0 validation errors and 0 LL(1) conflicts.

- [ ] **Step 1: Write the failing unit tests in `tools/tests/test_ll1_check.py`**

Create `tools/tests/test_ll1_check.py`:

```python
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import ll1_check


class TestLL1Check(unittest.TestCase):
    def test_valid_ll1_expression_grammar(self):
        src = """
        # Simple LL(1) arithmetic grammar
        expr = term expr_tail ;
        expr_tail = '+' term expr_tail | EMPTY ;
        term = factor term_tail ;
        term_tail = '*' factor term_tail | EMPTY ;
        factor = '(' expr ')' | IDENT ;
        """
        g = ll1_check.parse_grammar(src)
        table, conflicts = ll1_check.build_ll1_table(g)
        self.assertEqual(conflicts, [])
        self.assertEqual(table[("expr", "IDENT")], ["term", "expr_tail"])
        self.assertEqual(table[("expr_tail", "'+'")], ["'+'", "term", "expr_tail"])
        self.assertEqual(table[("expr_tail", "')'")], [])
        self.assertEqual(table[("expr_tail", "EOF")], [])

    def test_detects_first_first_conflict(self):
        src = """
        stmt = IDENT '=' IDENT | IDENT '(' ')' ;
        """
        g = ll1_check.parse_grammar(src)
        _, conflicts = ll1_check.build_ll1_table(g)
        self.assertTrue(any("FIRST/FIRST" in c and "stmt" in c and "IDENT" in c for c in conflicts), conflicts)

    def test_detects_first_follow_conflict(self):
        src = """
        if_stmt = 'if' IDENT then_part else_opt ;
        then_part = if_stmt | 'do' ;
        else_opt = 'else' 'do' | EMPTY ;
        """
        g = ll1_check.parse_grammar(src)
        _, conflicts = ll1_check.build_ll1_table(g)
        self.assertTrue(any("else_opt" in c and "'else'" in c for c in conflicts), conflicts)

    def test_detects_direct_left_recursion(self):
        src = """
        expr = expr '+' IDENT | IDENT ;
        """
        g = ll1_check.parse_grammar(src)
        _, conflicts = ll1_check.build_ll1_table(g)
        self.assertTrue(len(conflicts) > 0)

    def test_detects_undefined_nonterminal(self):
        src = """
        start = missing_rule ;
        """
        with self.assertRaises(ValueError) as ctx:
            ll1_check.parse_grammar(src)
        self.assertIn("missing_rule", str(ctx.exception))

    def test_detects_duplicate_rule_definition(self):
        src = """
        start = IDENT ;
        start = INT_LIT ;
        """
        with self.assertRaises(ValueError) as ctx:
            ll1_check.parse_grammar(src)
        self.assertIn("duplicate", str(ctx.exception).lower())


if __name__ == "__main__":
    unittest.main()
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `python3 -m unittest discover -s tools/tests -p "test_ll1_check.py" -v`
Expected: FAIL with `ModuleNotFoundError: No module named 'll1_check'`.

- [ ] **Step 3: Implement `tools/ll1_check.py`**

Create `tools/ll1_check.py`:

```python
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
                if tv == EPSILON and current:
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

    return table, conflicts


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="Verify strict LL(1) compliance of a Faro BNF grammar.")
    ap.add_argument("grammar", type=Path, help="Path to .ebnf file")
    ap.add_argument("--dump-table", action="store_true", help="Print parse table as JSON")
    args = ap.parse_args(argv)

    try:
        g = parse_grammar(args.grammar.read_text(encoding="utf-8"))
    except ValueError as exc:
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
```

- [ ] **Step 4: Run tests to verify they pass**

Run: `python3 -m unittest discover -s tools/tests -p "test_ll1_check.py" -v`
Expected: PASS (6 tests OK).

- [ ] **Step 5: Commit**

```bash
git add tools/ll1_check.py tools/tests/test_ll1_check.py
git commit -m "feat(tools): add strict LL(1) grammar verifier and unit tests"
```

---

### Task 3: Author Formal Lexer Spec & Complete LL(1) Grammar (`spec/grammar/`)

**Files:**
- Create: `spec/grammar/lexer_spec.md`
- Create: `spec/grammar/faro.ebnf`
- Modify: `tools/tests/test_ll1_check.py` (add test asserting `spec/grammar/faro.ebnf` is strictly LL(1) and uses all 41 keywords)

**Interfaces:**
- Consumes: `tools/ll1_check.py` (`parse_grammar`, `build_ll1_table`)
- Produces:
  - `spec/grammar/lexer_spec.md`: canonical token definitions and delimiter-stack newline `SEMI` insertion rule consumed by `tools/grammar_parse_smoke.py` and Plan 2's Rust lexer (`faro-syntax`).
  - `spec/grammar/faro.ebnf`: complete strict LL(1) grammar consumed by `tools/ll1_check.py`, `tools/grammar_parse_smoke.py`, and Plan 2's Rust parser.

- [ ] **Step 1: Add the failing test for `spec/grammar/faro.ebnf` in `tools/tests/test_ll1_check.py`**

Append to `TestLL1Check` in `tools/tests/test_ll1_check.py`:

```python
    def test_faro_grammar_is_strictly_ll1_and_covers_all_41_keywords(self):
        grammar_path = Path(__file__).resolve().parents[2] / "spec" / "grammar" / "faro.ebnf"
        self.assertTrue(grammar_path.exists(), f"Missing {grammar_path}")
        g = ll1_check.parse_grammar(grammar_path.read_text(encoding="utf-8"))
        table, conflicts = ll1_check.build_ll1_table(g)
        self.assertEqual(conflicts, [], "\n".join(conflicts))
        self.assertGreater(len(table), 100)

        expected_keywords = {
            "mod", "pub", "use", "fn", "struct", "enum", "trait", "impl",
            "type", "const", "static", "extern", "cap",
            "let", "mut", "self", "inout", "take", "unique", "view", "unsafe",
            "if", "else", "match", "for", "in", "while", "return", "break",
            "continue", "fail", "await",
            "uses", "with", "contract", "require", "ensure", "onfail",
            "invariant", "decreases", "comptime",
        }
        self.assertEqual(len(expected_keywords), 41)
        grammar_kw_terminals = {
            t.strip("'") for t in g.terminals if t.startswith("'") and t.strip("'").isalpha()
        }
        # 'true' and 'false' are boolean literals, not keywords
        grammar_kw_terminals -= {"true", "false"}
        self.assertEqual(grammar_kw_terminals, expected_keywords)
```

- [ ] **Step 2: Run test to verify it fails**

Run: `python3 -m unittest discover -s tools/tests -p "test_ll1_check.py" -v`
Expected: FAIL with `Missing .../spec/grammar/faro.ebnf`.

- [ ] **Step 3: Write `spec/grammar/lexer_spec.md`**

Create `spec/grammar/lexer_spec.md`:

```markdown
# Faro v0.2 Lexical Specification

This document defines the exact lexical rules shared by `tools/grammar_parse_smoke.py` (SP1) and `faro-syntax` (SP2 / Plan 2).

## 1. Comments & Whitespace

- Line comments: `//` to end of line (`///` doc comments are attached to trivia by `faro-syntax`, ignored as comments by the smoke lexer).
- Block comments: `/* ... */` (nested block comments supported).
- Horizontal whitespace: space (`0x20`), tab (`0x09`), carriage return (`0x0D`) are skipped.
- Newline (`0x0A`): triggers the Automatic Statement Termination rule (§4).

## 2. Reserved Keywords (41)

| Category | Keywords |
| :--- | :--- |
| Module & declarations (13) | `mod` `pub` `use` `fn` `struct` `enum` `trait` `impl` `type` `const` `static` `extern` `cap` |
| Bindings, ownership & value form (8) | `let` `mut` `self` `inout` `take` `unique` `view` `unsafe` |
| Control flow & concurrency (11) | `if` `else` `match` `for` `in` `while` `return` `break` `continue` `fail` `await` |
| Capabilities, contracts & comptime (9) | `uses` `with` `contract` `require` `ensure` `onfail` `invariant` `decreases` `comptime` |

## 3. Literals, Identifiers & Operators

- Boolean literals: `true`, `false` (distinct terminals `'true'`, `'false'`, not counted in the 41 keywords).
- `IDENT`: `[A-Za-z_][A-Za-z0-9_]*` excluding the 41 keywords and `true`/`false`.
- `INT_LIT`: `0x[0-9a-fA-F_]+` | `0b[01_]+` | `0o[0-7_]+` | `[0-9][0-9_]*`.
- `FLOAT_LIT`: `[0-9][0-9_]*\.[0-9][0-9_]*([eE][+-]?[0-9_]+)?` (must NOT consume `0..10` as a float: a `.` followed by `.` is tokenized as `INT_LIT` + `..`).
- `STRING_LIT`: `"([^"\\\n]|\\.)*"`.
- `CHAR_LIT`: `'([^'\\\n]|\\.)'`.
- Multi-char punctuation/operators (maximal munch): `->`, `=>`, `..`, `||`, `&&`, `==`, `!=`, `<=`, `>=`, `<<`, `>>`.
- Single-char punctuation/operators: `(`, `)`, `{`, `}`, `[`, `]`, `,`, `:`, `;` (`SEMI`), `.`, `@`, `?`, `=`, `+`, `-`, `*`, `/`, `%`, `!`, `&`, `|`, `^`, `<`, `>`.

## 4. Automatic Statement Termination (Delimiter-Stack `SEMI` Rule)

Explicit `;` always emits `SEMI`.

The lexer maintains a delimiter stack `delim_stack`:
- Push `'('` on `(`, `'['` on `[`, `'{'` on `{`.
- Pop on matching `)`, `]`, `}`.

When a newline (`\n`) is encountered:
1. It is eligible to insert a virtual `SEMI` **only if**:
   - `delim_stack` is empty OR `delim_stack[-1] == '{'`; AND
   - the previous emitted token is in `STMT_END_TOKENS`:
     `{ IDENT, INT_LIT, FLOAT_LIT, STRING_LIT, CHAR_LIT, 'true', 'false', 'self', ')', ']', '}', '?', 'break', 'continue', 'return', 'await', '>' }`.
2. Look ahead past any whitespace, comments, and further newlines to the next real token `next_tok`.
   - Suppress virtual `SEMI` if `next_tok` is in `CONTINUATION_TOKENS`:
     `{ 'else', 'contract', 'invariant', 'decreases', '{', '.' }`.
   - Suppress virtual `SEMI` if `next_tok` is `EOF` or `SEMI`.
3. Otherwise emit a single `SEMI` token (coalescing consecutive blank lines into at most one virtual `SEMI`).

## 5. Nested Generic Angle-Bracket Splitting (`>>`)

The lexer greedily tokenizes `>>` as `'>>'`. In type-argument positions where the LL(1) parser expects `'>'` (or an ε-reduction whose `FOLLOW` contains `'>'` and not `'>>'`), the parser splits `'>>'` into two `'>'` tokens so nested generics such as `Option<Ref<V>>` and `Vec<Handle<T>>` parse cleanly while `a >> 2` remains a single right-shift operator.
```

- [ ] **Step 4: Write `spec/grammar/faro.ebnf`**

Create `spec/grammar/faro.ebnf`:

```ebnf
# Faro v0.2 Complete Formal Grammar (Strict LL(1) BNF)
# Verified by: python3 tools/ll1_check.py spec/grammar/faro.ebnf
# Convention:
#   - lowercase_ident : nonterminal
#   - 'literal'       : keyword, boolean literal, or operator/punctuation terminal
#   - UPPERCASE_IDENT : lexer token class (IDENT, INT_LIT, FLOAT_LIT, STRING_LIT, CHAR_LIT, SEMI)
#   - EMPTY           : epsilon production

file = semi_opt item_list ;

semi_opt = SEMI semi_opt | EMPTY ;

item_list = item semi_opt item_list | EMPTY ;

item
    = attr_list item_after_attrs
    | 'comptime' block
    ;

attr_list = attr semi_opt attr_list | EMPTY ;

attr = '@' IDENT attr_args_opt ;

attr_args_opt = '(' attr_arg_list ')' | EMPTY ;

attr_arg_list = attr_arg attr_arg_tail | EMPTY ;

attr_arg_tail = ',' attr_arg_after_comma | EMPTY ;

attr_arg_after_comma = attr_arg attr_arg_tail | EMPTY ;

attr_arg
    = IDENT
    | INT_LIT
    | FLOAT_LIT
    | STRING_LIT
    | CHAR_LIT
    | 'true'
    | 'false'
    ;

item_after_attrs = pub_opt item_body ;

pub_opt = 'pub' | EMPTY ;

item_body
    = fn_decl
    | struct_decl
    | enum_decl
    | trait_decl
    | impl_decl
    | cap_decl
    | type_alias
    | const_decl
    | static_decl
    | extern_block
    | use_decl
    | mod_decl
    ;

# ---------------------------------------------------------------------------
# Functions, Generics, Parameters & Contracts
# ---------------------------------------------------------------------------

fn_decl = fn_sig contract_opt block ;

fn_sig = 'fn' IDENT generics_opt '(' param_list_opt ')' ret_type_opt uses_opt ;

generics_opt = '<' gparam gparam_tail '>' | EMPTY ;

gparam_tail = ',' gparam_after_comma | EMPTY ;

gparam_after_comma = gparam gparam_tail | EMPTY ;

gparam
    = 'cap' IDENT
    | IDENT bound_opt
    ;

bound_opt = ':' bound bound_tail | EMPTY ;

bound_tail = '+' bound bound_tail | EMPTY ;

bound = type_path type_args_opt ;

param_list_opt = param param_list_tail | EMPTY ;

param_list_tail = ',' param_after_comma | EMPTY ;

param_after_comma = param param_list_tail | EMPTY ;

param = param_mode_opt param_target ;

param_mode_opt = 'inout' | 'take' | EMPTY ;

param_target
    = 'self'
    | IDENT ':' type
    ;

ret_type_opt = '->' ret_type | EMPTY ;

ret_type = non_fn_type err_set_opt ;

err_set_opt = '!' type_path err_set_tail | EMPTY ;

err_set_tail = '|' type_path err_set_tail | EMPTY ;

uses_opt = 'uses' '[' type_path_list_opt ']' | EMPTY ;

type_path_list_opt = type_path type_path_list_tail | EMPTY ;

type_path_list_tail = ',' type_path_after_comma | EMPTY ;

type_path_after_comma = type_path type_path_list_tail | EMPTY ;

contract_opt = 'contract' '{' semi_opt contract_clause_list '}' | EMPTY ;

contract_clause_list = contract_clause semi_opt contract_clause_list | EMPTY ;

contract_clause
    = 'require' expr
    | 'ensure' expr
    | 'onfail' expr
    ;

# ---------------------------------------------------------------------------
# Type, Trait, Capability, Static, Extern, Use & Module Declarations
# ---------------------------------------------------------------------------

struct_decl = struct_mod_opt 'struct' IDENT generics_opt '{' semi_opt struct_member_list '}' ;

struct_mod_opt = 'unique' | 'view' | EMPTY ;

struct_member_list = struct_member struct_sep_opt struct_member_list | EMPTY ;

struct_sep_opt = ',' struct_sep_opt | SEMI struct_sep_opt | EMPTY ;

struct_member
    = pub_opt IDENT ':' type
    | 'invariant' expr
    ;

enum_decl = 'enum' IDENT generics_opt '{' semi_opt enum_variant_list '}' ;

enum_variant_list = enum_variant struct_sep_opt enum_variant_list | EMPTY ;

enum_variant = IDENT enum_payload_opt ;

enum_payload_opt = '(' type_list_opt ')' | EMPTY ;

trait_decl = 'trait' IDENT generics_opt '{' semi_opt fn_sig_list '}' ;

fn_sig_list = fn_sig semi_opt fn_sig_list | EMPTY ;

impl_decl = 'impl' generics_opt named_type impl_for_opt uses_opt '{' semi_opt impl_item_list '}' ;

impl_for_opt = 'for' type | EMPTY ;

impl_item_list = attr_list pub_opt fn_decl semi_opt impl_item_list | EMPTY ;

cap_decl = 'cap' IDENT cap_body ;

cap_body
    = '{' semi_opt fn_sig_list '}'
    | '=' '[' type_path_list_opt ']'
    ;

type_alias = 'type' IDENT generics_opt '=' type ;

const_decl = 'const' IDENT ':' type '=' expr ;

static_decl = 'static' mut_opt IDENT ':' type '=' expr ;

mut_opt = 'mut' | EMPTY ;

extern_block = 'extern' STRING_LIT '{' semi_opt fn_sig_list '}' ;

use_decl = 'use' IDENT use_tail ;

use_tail = '.' use_after_dot | EMPTY ;

use_after_dot
    = IDENT use_tail
    | '{' ident_list_opt '}'
    ;

ident_list_opt = IDENT ident_list_tail | EMPTY ;

ident_list_tail = ',' ident_after_comma | EMPTY ;

ident_after_comma = IDENT ident_list_tail | EMPTY ;

mod_decl = 'mod' IDENT mod_body_opt ;

mod_body_opt = '{' semi_opt item_list '}' | EMPTY ;

# ---------------------------------------------------------------------------
# Types
# ---------------------------------------------------------------------------

type
    = fn_type
    | non_fn_type
    ;

fn_type = 'fn' '(' fn_param_type_list_opt ')' ret_type_opt uses_opt ;

fn_param_type_list_opt = fn_param_type fn_param_type_tail | EMPTY ;

fn_param_type_tail = ',' fn_param_type_after_comma | EMPTY ;

fn_param_type_after_comma = fn_param_type fn_param_type_tail | EMPTY ;

fn_param_type = param_mode_opt type ;

non_fn_type
    = 'static' named_type
    | '(' type_list_opt ')'
    | '[' type SEMI expr ']'
    | named_type
    ;

named_type = type_path type_args_opt ;

type_path = IDENT type_path_tail ;

type_path_tail = '.' IDENT type_path_tail | EMPTY ;

type_args_opt = '<' type_list_opt '>' | EMPTY ;

type_list_opt = type type_list_tail | EMPTY ;

type_list_tail = ',' type_after_comma | EMPTY ;

type_after_comma = type type_list_tail | EMPTY ;

# ---------------------------------------------------------------------------
# Statements & Blocks
# ---------------------------------------------------------------------------

block = '{' semi_opt stmt_list '}' ;

stmt_list = stmt semi_opt stmt_list | EMPTY ;

stmt
    = let_stmt
    | return_stmt
    | fail_stmt
    | 'break'
    | 'continue'
    | while_stmt
    | for_stmt
    | with_stmt
    | expr assign_opt
    ;

let_stmt = 'let' mut_opt pattern type_annot_opt '=' expr ;

type_annot_opt = ':' type | EMPTY ;

return_stmt = 'return' opt_expr ;

opt_expr = expr | EMPTY ;

fail_stmt = 'fail' expr ;

while_stmt = 'while' expr loop_clause_list block ;

loop_clause_list
    = 'invariant' expr loop_clause_list
    | 'decreases' expr loop_clause_list
    | EMPTY
    ;

for_stmt = 'for' inout_opt pattern 'in' expr block ;

inout_opt = 'inout' | EMPTY ;

with_stmt = 'with' '{' semi_opt binding_list_opt '}' block ;

binding_list_opt = binding binding_sep_opt | EMPTY ;

binding_sep_opt = ',' binding_after_sep | SEMI binding_after_sep | EMPTY ;

binding_after_sep = binding binding_sep_opt | EMPTY ;

binding = IDENT ':' inout_opt expr ;

assign_opt = '=' expr | EMPTY ;

# ---------------------------------------------------------------------------
# Expressions (Strict LL(1) Precedence Hierarchy + Left-Factored Named Args)
# ---------------------------------------------------------------------------

expr
    = closure
    | or_expr
    ;

closure
    = '||' expr
    | '|' cparam_list_opt '|' expr
    ;

cparam_list_opt = cparam cparam_list_tail | EMPTY ;

cparam_list_tail = ',' cparam_after_comma | EMPTY ;

cparam_after_comma = cparam cparam_list_tail | EMPTY ;

cparam = inout_opt IDENT ;

or_expr = and_expr or_tail ;

or_tail = '||' and_expr or_tail | EMPTY ;

and_expr = cmp_expr and_tail ;

and_tail = '&&' cmp_expr and_tail | EMPTY ;

cmp_expr = range_expr cmp_tail ;

cmp_tail
    = '==' range_expr
    | '!=' range_expr
    | '<' range_expr
    | '<=' range_expr
    | '>' range_expr
    | '>=' range_expr
    | EMPTY
    ;

range_expr = bitor_expr range_tail ;

range_tail = '..' bitor_expr | EMPTY ;

bitor_expr = bitxor_expr bitor_tail ;

bitor_tail = '|' bitxor_expr bitor_tail | EMPTY ;

bitxor_expr = bitand_expr bitxor_tail ;

bitxor_tail = '^' bitand_expr bitxor_tail | EMPTY ;

bitand_expr = shift_expr bitand_tail ;

bitand_tail = '&' shift_expr bitand_tail | EMPTY ;

shift_expr = add_expr shift_tail ;

shift_tail
    = '<<' add_expr shift_tail
    | '>>' add_expr shift_tail
    | EMPTY
    ;

add_expr = mul_expr add_tail ;

add_tail
    = '+' mul_expr add_tail
    | '-' mul_expr add_tail
    | EMPTY
    ;

mul_expr = unary_expr mul_tail ;

mul_tail
    = '*' unary_expr mul_tail
    | '/' unary_expr mul_tail
    | '%' unary_expr mul_tail
    | EMPTY
    ;

unary_expr
    = '-' unary_expr
    | '!' unary_expr
    | postfix_expr
    ;

postfix_expr = primary postfix_tail ;

postfix_tail
    = '.' postfix_dot postfix_tail
    | '?' postfix_tail
    | '[' expr ']' postfix_tail
    | '(' arg_list_opt ')' postfix_tail
    | EMPTY
    ;

postfix_dot
    = IDENT
    | 'await'
    ;

primary
    = IDENT
    | primary_no_ident
    ;

primary_no_ident
    = INT_LIT
    | FLOAT_LIT
    | STRING_LIT
    | CHAR_LIT
    | 'true'
    | 'false'
    | 'self'
    | '(' expr_list_opt ')'
    | '[' array_lit_opt ']'
    | if_expr
    | match_expr
    | 'unsafe' block
    | 'comptime' block
    | block
    ;

expr_list_opt = expr expr_list_tail | EMPTY ;

expr_list_tail = ',' expr_after_comma | EMPTY ;

expr_after_comma = expr expr_list_tail | EMPTY ;

array_lit_opt = expr array_lit_tail | EMPTY ;

array_lit_tail
    = SEMI expr
    | ',' expr_after_comma
    | EMPTY
    ;

if_expr = 'if' expr block opt_else ;

opt_else = 'else' else_tail | EMPTY ;

else_tail
    = block
    | 'if' expr block opt_else
    ;

match_expr = 'match' expr '{' semi_opt match_arm_list '}' ;

match_arm_list = match_arm struct_sep_opt match_arm_list | EMPTY ;

match_arm = pattern '=>' arm_body ;

arm_body
    = 'fail' expr
    | 'return' opt_expr
    | 'break'
    | 'continue'
    | expr
    ;

arg_list_opt = arg arg_list_tail | EMPTY ;

arg_list_tail = ',' arg_after_comma | EMPTY ;

arg_after_comma = arg arg_list_tail | EMPTY ;

arg
    = 'inout' expr
    | IDENT arg_after_ident
    | closure
    | expr_no_ident_start
    ;

arg_after_ident
    = ':' inout_opt expr
    | postfix_tail mul_tail add_tail shift_tail bitand_tail bitxor_tail bitor_tail range_tail cmp_tail and_tail or_tail
    ;

expr_no_ident_start
    = unary_no_ident mul_tail add_tail shift_tail bitand_tail bitxor_tail bitor_tail range_tail cmp_tail and_tail or_tail
    ;

unary_no_ident
    = '-' unary_expr
    | '!' unary_expr
    | primary_no_ident postfix_tail
    ;

# ---------------------------------------------------------------------------
# Patterns
# ---------------------------------------------------------------------------

pattern
    = IDENT pattern_after_ident
    | INT_LIT
    | FLOAT_LIT
    | STRING_LIT
    | CHAR_LIT
    | 'true'
    | 'false'
    | '(' pattern_list_opt ')'
    ;

pattern_after_ident
    = '.' IDENT pattern_after_ident
    | '(' pattern_list_opt ')'
    | EMPTY
    ;

pattern_list_opt = pattern pattern_list_tail | EMPTY ;

pattern_list_tail = ',' pattern_after_comma | EMPTY ;

pattern_after_comma = pattern pattern_list_tail | EMPTY ;
```

- [ ] **Step 5: Run LL(1) verifier and unit tests**

Run: `python3 tools/ll1_check.py spec/grammar/faro.ebnf && python3 -m unittest discover -s tools/tests -p "test_ll1_check.py" -v`
Expected:
```text
OK: spec/grammar/faro.ebnf is strictly LL(1) (... nonterminals, ... terminals, ... table entries, 0 conflicts)
```
and all 7 unit tests PASS.

- [ ] **Step 6: Commit**

```bash
git add spec/grammar/lexer_spec.md spec/grammar/faro.ebnf tools/tests/test_ll1_check.py
git commit -m "feat(spec): add formal lexer spec and strict LL(1) Faro grammar"
```

---

### Task 4: Build Table-Driven LL(1) Smoke Parser & Golden Syntax Corpus

**Files:**
- Create: `tools/grammar_parse_smoke.py`
- Create: `tools/tests/test_grammar_smoke.py`
- Create: `spec/examples/valid/01_ledger_contract.faro`
- Create: `spec/examples/valid/02_view_lexer.faro`
- Create: `spec/examples/valid/03_capabilities_with.faro`
- Create: `spec/examples/valid/04_concurrency_scope.faro`
- Create: `spec/examples/valid/05_systems_static_ffi.faro`
- Create: `spec/examples/valid/06_kernel_uart.faro`
- Create: `spec/examples/valid/07_service_order_test.faro`
- Create: `spec/examples/valid/08_ui_counter_view.faro`
- Create: `spec/examples/valid/09_verify_find.faro`
- Create: `spec/examples/valid/10_grammar_edge_cases.faro`
- Create: `spec/examples/invalid/01_rust_ref_borrow.faro`
- Create: `spec/examples/invalid/02_rust_brace_struct.faro`
- Create: `spec/examples/invalid/03_rust_turbofish.faro`
- Create: `spec/examples/invalid/04_rust_async_fn.faro`

**Interfaces:**
- Consumes: `tools/ll1_check.py` (`parse_grammar`, `build_ll1_table`, `is_terminal`, `EOF`), `spec/grammar/faro.ebnf`, `spec/grammar/lexer_spec.md`
- Produces: Python module `tools/grammar_parse_smoke.py` exporting:
  - `Token` dataclass (`kind: str`, `lexeme: str`, `line: int`, `col: int`)
  - `tokenize(source: str) -> list[Token]`
  - `LL1SmokeParser(grammar_path: Path)` with `.parse(source: str, filename: str = "<input>") -> None` (raises `ParseError` with line/col/expected on failure)
  - CLI: `python3 tools/grammar_parse_smoke.py <file_or_dir>...` exiting `0` iff all inputs parse cleanly.

- [ ] **Step 1: Create the golden valid & invalid `.faro` corpus files**

Create `spec/examples/valid/01_ledger_contract.faro`:
```faro
pub enum LedgerErr { Insufficient, Frozen }

pub struct Account {
    pub id: u64,
    pub balance: u64,
    pub frozen: bool,
    pub updated_at: u64,
}

/// 扣减账户余额并返回新余额；失败时账户余额与更新时间保持不变
pub fn debit(inout acc: Account, amount: u64) -> u64 ! LedgerErr uses [Clock]
contract {
    require amount > 0
    ensure  result == old(acc.balance) - amount
    ensure  acc.balance == result
    onfail  acc.balance == old(acc.balance)
    onfail  acc.updated_at == old(acc.updated_at)
} {
    if acc.frozen { fail LedgerErr.Frozen }
    if acc.balance < amount { fail LedgerErr.Insufficient }
    acc.balance = acc.balance - amount
    acc.updated_at = Clock.now()
    return acc.balance
}
```

Create `spec/examples/valid/02_view_lexer.faro`:
```faro
pub view struct Lexer {
    src: str,
    pos: usize,
}

pub view struct Word {
    pub text: str,
}

impl Lexer {
    pub fn new(src: str) -> Lexer {
        return Lexer(src: src, pos: 0)
    }

    pub fn next(inout self) -> Option<Word> {
        while self.pos < self.src.len() && self.src.byte_at(self.pos) == 0x20 {
            self.pos = self.pos + 1
        }
        if self.pos >= self.src.len() { return None }
        let start = self.pos
        while self.pos < self.src.len() && self.src.byte_at(self.pos) != 0x20 {
            self.pos = self.pos + 1
        }
        return Some(Word(text: self.src.slice(start, self.pos)))
    }
}

fn first_and_last(input: str) -> (Option<Word>, Option<Word>) {
    let mut lx = Lexer.new(input)
    let first = lx.next()
    let mut last = first
    let mut next = lx.next()
    while next != None {
        last = next
        next = lx.next()
    }
    return (first, last)
}
```

Create `spec/examples/valid/03_capabilities_with.faro`:
```faro
pub cap Db {
    fn find_user(self, id: u64) -> User ! DbErr uses [Alloc, Async]
    fn insert_order(self, user_id: u64, amount_cents: u64) -> OrderId ! DbErr uses [Alloc, Async]
}

pub cap Backend = [Alloc, Async, Db]

pub fn map<T, U, cap C>(xs: Slice<T>, f: fn(T) -> U uses [C]) -> Vec<U> uses [Alloc, C] {
    let mut out: Vec<U> = Vec.new()
    for x in xs {
        out.push(f(x))
    }
    return out
}

impl Db for PgPool uses [Net] {
    fn find_user(self, id: u64) -> User ! DbErr uses [Alloc, Async] {
        return self.query_user(id).await?
    }
    fn insert_order(self, user_id: u64, amount_cents: u64) -> OrderId ! DbErr uses [Alloc, Async] {
        return self.exec_insert(user_id, amount_cents).await?
    }
}

pub fn run_with_pool(pg_pool: PgPool, req: OrderReq) -> OrderId ! ApiErr | DbErr uses [Alloc, Async, Net] {
    with { Db: pg_pool } {
        return create_order(req).await?
    }
}
```

Create `spec/examples/valid/04_concurrency_scope.faro`:
```faro
pub fn load_both(inout profile: Profile, data: Slice<u8>) -> u64 ! NetErr uses [Alloc, Async, Net] {
    task.scope(|s| {
        s.spawn(|| load_profile(inout profile).await)
        s.spawn_parallel(|| checksum(data))
    }).await?
    return 0
}

pub fn read_frame(sock: Socket, take buf: Vec<u8>) -> (usize, Vec<u8>) ! NetErr uses [Alloc, Async, Net] {
    let (n, buf) = Net.read(sock, buf).await?
    return (n, buf)
}
```

Create `spec/examples/valid/05_systems_static_ffi.faro`:
```faro
static TICKS: Atomic<u64> = Atomic.new(0)
static BANNER: static str = "faro kernel v0"
static mut BOOT_STACK: [u8; 16384] = [0; 16384]

extern "C" {
    fn memcmp(a: Ptr<u8>, b: Ptr<u8>, n: usize) -> i32
}

@export("C")
pub fn faro_ledger_debit(a: Ptr<u8>, b: Ptr<u8>, n: usize) -> i32 uses [Ffi] {
    return unsafe { memcmp(a, b, n) }
}

@interrupt
pub fn timer_isr() uses [Global] {
    TICKS.fetch_add(1, Ordering.Relaxed)
}

@panic_handler
pub fn on_panic(info: PanicInfo) -> Never uses [Hardware] {
    while true { unsafe { Hardware.asm("wfi") } }
}
```

Create `spec/examples/valid/06_kernel_uart.faro`:
```faro
@repr(C)
pub struct Ns16550Regs {
    thr: Volatile<u8>,
    _reserved: [u8; 4],
    lsr: Volatile<u8>,
}

comptime { assert(size_of(Ns16550Regs) == 6) }

pub cap Uart {
    fn write_byte(inout self, b: u8)
}

pub unique struct Ns16550 {
    regs: Mmio<Ns16550Regs>,
}

impl Ns16550 {
    pub fn new(take regs: Mmio<Ns16550Regs>) -> Ns16550 {
        return Ns16550(regs: regs)
    }
}

impl Uart for Ns16550 uses [Hardware] {
    fn write_byte(inout self, b: u8) {
        while (self.regs.lsr.read() & 0x20) == 0 {}
        self.regs.thr.write(b)
    }
}

fn console_print(s: str) {
    for b in s.bytes() { Uart.write_byte(b) }
}

@export("C")
@section(".text.boot")
pub fn kmain() -> Never uses [Hardware] {
    let regs: Mmio<Ns16550Regs> = unsafe { Hardware.map(0x1000_0000) }
    let mut uart0 = Ns16550.new(regs)
    with { Uart: inout uart0 } {
        console_print("hello, faro\n")
    }
    while true {}
}
```

Create `spec/examples/valid/07_service_order_test.faro`:
```faro
pub enum DbErr { NotFound, Timeout, Conflict }
pub enum ApiErr { UserNotFound }

pub struct User {
    pub id: u64,
    pub name: String,
}

pub struct OrderId {
    pub raw: u64,
    invariant raw > 0
}

pub struct OrderReq {
    pub user_id: u64,
    pub amount_cents: u64,
    invariant amount_cents > 0
}

pub fn create_order(req: OrderReq) -> OrderId ! ApiErr | DbErr uses [Backend] {
    let user = match Db.find_user(req.user_id).await {
        Ok(u) => u,
        Err(DbErr.NotFound) => fail ApiErr.UserNotFound,
        Err(e) => fail e,
    }
    return Db.insert_order(user.id, req.amount_cents).await?
}

@test
fn missing_user_maps_to_api_err() {
    let db = FakeDb.empty()
    with { Db: db } {
        let r = create_order(OrderReq(user_id: 7, amount_cents: 100)).await
        assert(r == Err(ApiErr.UserNotFound))
    }
}
```

Create `spec/examples/valid/08_ui_counter_view.faro`:
```faro
pub fn counter_view(count: Signal<i32>) -> View uses [Alloc, Ui] {
    let label = String.fmt("Count: {}", [Ui.read(count).to_string()])
    return ui.vstack(gap: 12, children: [
        ui.text(label),
        ui.button(label: "Increment", on_click: || Ui.update(count, |v| v + 1)),
    ])
}
```

Create `spec/examples/valid/09_verify_find.faro`:
```faro
@verify
pub fn find(xs: Slice<u32>, key: u32) -> Option<usize>
contract {
    ensure match result {
        Some(i) => i < xs.len() && xs[i] == key,
        None    => forall(0..xs.len(), |j| xs[j] != key),
    }
} {
    let mut i: usize = 0
    while i < xs.len()
        invariant i <= xs.len()
        invariant forall(0..i, |j| xs[j] != key)
        decreases xs.len() - i
    {
        if xs[i] == key { return Some(i) }
        i = i + 1
    }
    return None
}
```

Create `spec/examples/valid/10_grammar_edge_cases.faro`:
```faro
use std.collections.{Vec, Map}
use std.io

mod helpers {
    pub const MAX_ITEMS: usize = 128
    pub type Callback = fn(u64) -> bool uses [Clock]

    pub trait Hash {
        fn hash(self) -> u64
    }

    pub enum Tree<T> {
        Leaf(T),
        Empty,
    }
}

pub fn control_and_semis(inout xs: Vec<u32>) -> (fn(u32) -> u32) {
    console_print("tick="); console_print_u64(42)
    for inout x in xs {
        if x == 0 {
            continue
        } else if x == 1 {
            break
        } else {
            x = x + 1
        }
    }
    return |v| v + 1
}
```

Create `spec/examples/invalid/01_rust_ref_borrow.faro`:
```faro
pub fn bad(x: &u64) -> u64 {
    return *x
}
```

Create `spec/examples/invalid/02_rust_brace_struct.faro`:
```faro
pub fn bad() -> Account {
    return Account { id: 1, balance: 0 }
}
```

Create `spec/examples/invalid/03_rust_turbofish.faro`:
```faro
pub fn bad() -> Vec<u8> uses [Alloc] {
    return Vec::<u8>::new()
}
```

Create `spec/examples/invalid/04_rust_async_fn.faro`:
```faro
pub async fn bad() -> u64 {
    return 1
}
```

- [ ] **Step 2: Write the failing tests in `tools/tests/test_grammar_smoke.py`**

Create `tools/tests/test_grammar_smoke.py`:

```python
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import grammar_parse_smoke as smoke

REPO_ROOT = Path(__file__).resolve().parents[2]
GRAMMAR_PATH = REPO_ROOT / "spec" / "grammar" / "faro.ebnf"
VALID_DIR = REPO_ROOT / "spec" / "examples" / "valid"
INVALID_DIR = REPO_ROOT / "spec" / "examples" / "invalid"


class TestGrammarSmoke(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.parser = smoke.LL1SmokeParser(GRAMMAR_PATH)

    def test_lexer_inserts_semi_inside_closure_block_in_call(self):
        src = "fn f() { task.scope(|s| {\n a()\n b()\n}) }\n"
        kinds = [t.kind for t in smoke.tokenize(src)]
        # Between a() and b(), a virtual SEMI must appear
        self.assertIn("SEMI", kinds)
        self.parser.parse(src, "closure_block.faro")

    def test_lexer_suppresses_semi_before_contract_and_else(self):
        src = "pub fn f() -> u64\ncontract {\n require true\n} {\n if true { return 1 }\n else { return 2 }\n}\n"
        self.parser.parse(src, "contract_else.faro")

    def test_lexer_range_not_float(self):
        toks = smoke.tokenize("0..10")
        self.assertEqual([t.kind for t in toks], ["INT_LIT", "'..'", "INT_LIT", "EOF"])

    def test_nested_generics_and_right_shift(self):
        src = "pub fn f(x: Option<Ref<Vec<u8>>>) -> u64 { return 16 >> 2 }\n"
        self.parser.parse(src, "nested_generics.faro")

    def test_all_valid_examples_parse(self):
        files = sorted(VALID_DIR.glob("*.faro"))
        self.assertGreaterEqual(len(files), 10)
        for path in files:
            with self.subTest(file=path.name):
                self.parser.parse(path.read_text(encoding="utf-8"), str(path))

    def test_all_invalid_examples_fail(self):
        files = sorted(INVALID_DIR.glob("*.faro"))
        self.assertGreaterEqual(len(files), 4)
        for path in files:
            with self.subTest(file=path.name):
                with self.assertRaises(smoke.ParseError):
                    self.parser.parse(path.read_text(encoding="utf-8"), str(path))


if __name__ == "__main__":
    unittest.main()
```

- [ ] **Step 3: Run tests to verify they fail**

Run: `python3 -m unittest discover -s tools/tests -p "test_grammar_smoke.py" -v`
Expected: FAIL with `ModuleNotFoundError: No module named 'grammar_parse_smoke'`.

- [ ] **Step 4: Implement `tools/grammar_parse_smoke.py`**

Create `tools/grammar_parse_smoke.py`:

```python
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
    {"'else'", "'contract'", "'invariant'", "'decreases'", "'{'", "'.'", "SEMI", "EOF"}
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


def _raw_tokenize(source: str) -> list[Token]:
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
                raise ParseError(f"Unterminated block comment at {line}:{col}")
            continue

        if ch == ";":
            tokens.append(Token("SEMI", ";", line, col))
            i += 1
            col += 1
            continue

        if ch == '"':
            m = _STR_RE.match(source, i)
            if not m:
                raise ParseError(f"Unterminated string literal at {line}:{col}")
            lex = m.group()
            tokens.append(Token("STRING_LIT", lex, line, col))
            i = m.end()
            col += len(lex)
            continue

        if ch == "'":
            m = _CHAR_RE.match(source, i)
            if not m:
                raise ParseError(f"Invalid char literal or Rust lifetime at {line}:{col}")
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

        raise ParseError(f"Unexpected character {ch!r} at {line}:{col}")

    tokens.append(Token(ll1_check.EOF, "", line, col))
    return tokens


def tokenize(source: str) -> list[Token]:
    raw = _raw_tokenize(source)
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
        tokens = tokenize(source)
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
```

- [ ] **Step 5: Run smoke tests and CLI over the valid corpus**

Run: `python3 -m unittest discover -s tools/tests -p "test_grammar_smoke.py" -v && python3 tools/grammar_parse_smoke.py spec/examples/valid`
Expected: All 5 unit tests (including 10 valid subtests + 4 invalid subtests) PASS, and CLI prints `OK` for all 10 files.

- [ ] **Step 6: Commit**

```bash
git add spec/examples tools/grammar_parse_smoke.py tools/tests/test_grammar_smoke.py
git commit -m "feat(spec): add LL(1) smoke parser and golden valid/invalid syntax corpus"
```

---

### Task 5: Freeze Phase 0a Core Std / Prelude Stub (`spec/std/phase0a_prelude.faro`)

**Files:**
- Create: `spec/std/phase0a_prelude.faro`
- Modify: `tools/tests/test_grammar_smoke.py` (add test asserting `spec/std/phase0a_prelude.faro` parses cleanly)

**Interfaces:**
- Consumes: `spec/grammar/faro.ebnf`, `tools/grammar_parse_smoke.py`
- Produces: `spec/std/phase0a_prelude.faro` — frozen declaration surface for Phase 0a built-in types, capabilities, and methods needed by Plan 3 (compiler prelude registration) and Plan 5 (15 stress-test problems: zero-alloc parsers, Store+Handle graphs, UI Signal forms).

- [ ] **Step 1: Add the failing test in `tools/tests/test_grammar_smoke.py`**

Append to `TestGrammarSmoke` in `tools/tests/test_grammar_smoke.py`:

```python
    def test_phase0a_prelude_parses(self):
        prelude = REPO_ROOT / "spec" / "std" / "phase0a_prelude.faro"
        self.assertTrue(prelude.exists(), f"Missing {prelude}")
        self.parser.parse(prelude.read_text(encoding="utf-8"), str(prelude))
```

- [ ] **Step 2: Run test to verify it fails**

Run: `python3 -m unittest discover -s tools/tests -p "test_grammar_smoke.py" -v`
Expected: FAIL with `Missing .../spec/std/phase0a_prelude.faro`.

- [ ] **Step 3: Write `spec/std/phase0a_prelude.faro`**

Create `spec/std/phase0a_prelude.faro` (all bodies are minimal stubs inside valid Faro syntax; `faro-hir` in Plan 3 consumes the declarations and ignores built-in stub bodies):

```faro
// Phase 0a Frozen Core Prelude & Minimal Standard Library Declarations.
// Parsed by tools/grammar_parse_smoke.py and loaded by faroc in Plan 3.
// All built-in types and methods used across the 15 Phase 0a stress problems
// (zero-alloc parsers, Store+Handle graphs, UI Signal forms) are declared here.

// ---------------------------------------------------------------------------
// 1. Built-in Capabilities (Structural / Environment / Privileged)
// ---------------------------------------------------------------------------

pub cap Alloc {}
pub cap Async {}
pub cap Global {}
pub cap RawMem {}
pub cap Ffi {}

pub cap Clock {
    fn now(self) -> u64
}

pub cap Hardware {
    fn map<T>(self, addr: usize) -> Mmio<T>
    fn asm(self, instr: static str)
}

pub cap Ui {
    fn signal<T>(inout self, initial: T) -> Signal<T> uses [Alloc]
    fn read<T>(self, sig: Signal<T>) -> T
    fn try_read<T>(self, sig: Signal<T>) -> Option<T>
    fn set<T>(inout self, sig: Signal<T>, value: T)
    fn update<T>(inout self, sig: Signal<T>, f: fn(T) -> T)
    fn dispose<T>(inout self, sig: Signal<T>)
}

// ---------------------------------------------------------------------------
// 2. Core Errors & Enums
// ---------------------------------------------------------------------------

pub enum AllocErr { OutOfMemory }

pub enum Option<T> {
    Some(T),
    None,
}

pub enum Ordering {
    Relaxed,
    Acquire,
    Release,
    AcqRel,
    SeqCst,
}

// ---------------------------------------------------------------------------
// 3. Text: str (view) & String (shared)
// ---------------------------------------------------------------------------

pub view struct str {}
pub struct String {}

impl str {
    pub fn len(self) -> usize { return 0 }
    pub fn is_empty(self) -> bool { return false }
    pub fn byte_at(self, index: usize) -> u8 { return 0 }
    pub fn slice(self, start: usize, end: usize) -> str { return self }
    pub fn bytes(self) -> Slice<u8> { return Slice.empty() }
    pub fn starts_with(self, prefix: str) -> bool { return false }
    pub fn ends_with(self, suffix: str) -> bool { return false }
    pub fn trim(self) -> str { return self }
    pub fn eq(self, other: str) -> bool { return false }
    pub fn parse_u64(self) -> Option<u64> { return None }
    pub fn parse_i64(self) -> Option<i64> { return None }
    pub fn to_string(self) -> String uses [Alloc] { return "" }
}

impl String {
    pub fn new() -> String uses [Alloc] { return "" }
    pub fn len(self) -> usize { return 0 }
    pub fn is_empty(self) -> bool { return false }
    pub fn as_str(self) -> str { return "" }
    pub fn fmt(template: static str, args: Slice<String>) -> String uses [Alloc] { return "" }
    pub fn concat(parts: Slice<str>) -> String uses [Alloc] { return "" }
}

// ---------------------------------------------------------------------------
// 4. Views & Containers: Slice<T>, MutSlice<T>, Ref<T>, MutRef<T>, Vec<T>, Map<K, V>
// ---------------------------------------------------------------------------

pub view struct Slice<T> {}
pub view struct MutSlice<T> {}
pub view struct Ref<T> {}
pub view struct MutRef<T> {}

impl<T> Slice<T> {
    pub fn empty() -> Slice<T> { return Slice.empty() }
    pub fn len(self) -> usize { return 0 }
    pub fn is_empty(self) -> bool { return false }
    pub fn at(self, index: usize) -> Ref<T> { return self.at(index) }
    pub fn slice(self, start: usize, end: usize) -> Slice<T> { return self }
}

impl<T> MutSlice<T> {
    pub fn len(self) -> usize { return 0 }
    pub fn is_empty(self) -> bool { return false }
    pub fn at(self, index: usize) -> Ref<T> { return self.at(index) }
    pub fn at_mut(inout self, index: usize) -> MutRef<T> { return self.at_mut(index) }
    pub fn swap(inout self, i: usize, j: usize) {}
    pub fn as_slice(self) -> Slice<T> { return Slice.empty() }
}

pub struct Vec<T> {}

impl<T> Vec<T> {
    pub fn new() -> Vec<T> uses [Alloc] { return Vec.new() }
    pub fn with_capacity(cap: usize) -> Vec<T> uses [Alloc] { return Vec.new() }
    pub fn len(self) -> usize { return 0 }
    pub fn is_empty(self) -> bool { return false }
    pub fn push(inout self, take value: T) uses [Alloc] {}
    pub fn try_push(inout self, take value: T) -> () ! AllocErr uses [Alloc] { return () }
    pub fn pop(inout self) -> Option<T> { return None }
    pub fn at(self, index: usize) -> Ref<T> { return self.at(index) }
    pub fn at_mut(inout self, index: usize) -> MutRef<T> { return self.at_mut(index) }
    pub fn take_at(inout self, index: usize) -> T { return self.take_at(index) }
    pub fn swap(inout self, i: usize, j: usize) {}
    pub fn clear(inout self) {}
    pub fn as_slice(self) -> Slice<T> { return Slice.empty() }
    pub fn as_mut_slice(inout self) -> MutSlice<T> { return self.as_mut_slice() }
    pub fn copy(self) -> Vec<T> uses [Alloc] { return Vec.new() }
}

pub struct Map<K, V> {}

impl<K, V> Map<K, V> {
    pub fn new() -> Map<K, V> uses [Alloc] { return Map.new() }
    pub fn len(self) -> usize { return 0 }
    pub fn is_empty(self) -> bool { return false }
    pub fn contains(self, key: K) -> bool { return false }
    pub fn get(self, key: K) -> Option<Ref<V>> { return None }
    pub fn insert(inout self, take key: K, take value: V) -> Option<V> uses [Alloc] { return None }
    pub fn remove(inout self, key: K) -> Option<V> { return None }
    pub fn copy(self) -> Map<K, V> uses [Alloc] { return Map.new() }
}

// ---------------------------------------------------------------------------
// 5. Shared<T>, Store<T>, Handle<T>, Signal<T>
// ---------------------------------------------------------------------------

pub struct Shared<T> {}

impl<T> Shared<T> {
    pub fn new(take value: T) -> Shared<T> uses [Alloc] { return Shared.new(value) }
    pub fn try_new(take value: T) -> Shared<T> ! AllocErr uses [Alloc] { return Shared.new(value) }
    pub fn get(self) -> Ref<T> { return self.get() }
    pub fn update(take s: Shared<T>, f: fn(inout T)) -> Shared<T> uses [Alloc] { return s }
}

pub struct Handle<T> {}
pub struct Signal<T> {}
pub struct Store<T> {}

impl<T> Store<T> {
    pub fn new() -> Store<T> uses [Alloc] { return Store.new() }
    pub fn len(self) -> usize { return 0 }
    pub fn is_empty(self) -> bool { return false }
    pub fn insert(inout self, take value: T) -> Handle<T> uses [Alloc] { return self.insert(value) }
    pub fn get(self, h: Handle<T>) -> Option<Ref<T>> { return None }
    pub fn get_mut(inout self, h: Handle<T>) -> Option<MutRef<T>> { return None }
    pub fn contains(self, h: Handle<T>) -> bool { return false }
    pub fn remove(inout self, h: Handle<T>) -> Option<T> { return None }
    pub fn handles(self) -> Vec<Handle<T>> uses [Alloc] { return Vec.new() }
}

// ---------------------------------------------------------------------------
// 6. Systems Primitives: Atomic<T>, Mmio<T>, Volatile<T>, Ptr<T>, MutPtr<T>
// ---------------------------------------------------------------------------

pub struct Atomic<T> {}

impl<T> Atomic<T> {
    pub fn new(value: T) -> Atomic<T> { return Atomic.new(value) }
    pub fn load(self, order: Ordering) -> T { return self.load(order) }
    pub fn store(self, value: T, order: Ordering) {}
    pub fn fetch_add(self, delta: T, order: Ordering) -> T { return delta }
}

pub unique struct Mmio<T> {}
pub struct Volatile<T> {}

impl<T> Volatile<T> {
    pub fn read(self) -> T uses [Hardware] { return self.read() }
    pub fn write(self, value: T) uses [Hardware] {}
}

pub struct Ptr<T> {}
pub struct MutPtr<T> {}

// ---------------------------------------------------------------------------
// 7. Minimal UI View Constructors (for Phase 0a UI Signal Form Problems)
// ---------------------------------------------------------------------------

pub struct View {}

mod ui {
    pub fn text(content: String) -> View uses [Alloc] { return ui.text(content) }
    pub fn vstack(gap: u32, take children: Vec<View>) -> View uses [Alloc] { return ui.text("") }
    pub fn hstack(gap: u32, take children: Vec<View>) -> View uses [Alloc] { return ui.text("") }
    pub fn button(label: String, take on_click: fn() uses [Ui]) -> View uses [Alloc] { return ui.text("") }
    pub fn input(value: String, take on_change: fn(String) uses [Ui]) -> View uses [Alloc] { return ui.text("") }
    pub fn checkbox(checked: bool, take on_toggle: fn(bool) uses [Ui]) -> View uses [Alloc] { return ui.text("") }
}
```

- [ ] **Step 4: Run test to verify `phase0a_prelude.faro` parses cleanly**

Run: `python3 -m unittest discover -s tools/tests -p "test_grammar_smoke.py" -v`
Expected: PASS (6 tests OK, including `test_phase0a_prelude_parses`).

- [ ] **Step 5: Commit**

```bash
git add spec/std/phase0a_prelude.faro tools/tests/test_grammar_smoke.py
git commit -m "feat(spec): freeze Phase 0a core prelude and stdlib declaration stub"
```

---

### Task 6: Author `spec/ai-primer.md`, `spec/ai-std-card.md` & Automated Budget/Validity Checker

**Files:**
- Create: `tools/check_primer_budget.py`
- Create: `tools/tests/test_primer_budget.py`
- Create: `spec/ai-primer.md`
- Create: `spec/ai-std-card.md`

**Interfaces:**
- Consumes: `tools/grammar_parse_smoke.py` (`LL1SmokeParser`, `KEYWORDS`), `spec/grammar/faro.ebnf`
- Produces:
  - `spec/ai-primer.md` (core AI handbook, hard limit ≤ 6,000 tokens, target ≤ 4,500 tokens, embedded directly into `faro spec --ai` in Plan 2)
  - `spec/ai-std-card.md` (Phase 0a stdlib reference card, hard limit ≤ 1,500 tokens, provided alongside `ai-primer.md` in Plan 5)
  - `tools/check_primer_budget.py` exporting `estimate_tokens(text: str) -> int`, `extract_faro_blocks(md: str) -> list[tuple[int, str]]`, `check_primer(primer_path: Path, std_card_path: Path, grammar_path: Path) -> list[str]`

- [ ] **Step 1: Write the failing test in `tools/tests/test_primer_budget.py`**

Create `tools/tests/test_primer_budget.py`:

```python
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import check_primer_budget as cpb

REPO_ROOT = Path(__file__).resolve().parents[2]
PRIMER_PATH = REPO_ROOT / "spec" / "ai-primer.md"
STD_CARD_PATH = REPO_ROOT / "spec" / "ai-std-card.md"
GRAMMAR_PATH = REPO_ROOT / "spec" / "grammar" / "faro.ebnf"


class TestPrimerBudget(unittest.TestCase):
    def test_token_estimator_conservative(self):
        # Typical code + English prose should be at least 1 token per 4 chars
        sample = "pub fn debit(inout acc: Account, amount: u64) -> u64 ! LedgerErr uses [Clock]"
        est = cpb.estimate_tokens(sample)
        self.assertGreaterEqual(est, 15)

    def test_extracts_faro_fences_only(self):
        md = "```faro\npub fn a() {}\n```\n```rust\nfn b(&x: &u32) {}\n```\n"
        blocks = cpb.extract_faro_blocks(md)
        self.assertEqual(len(blocks), 1)
        self.assertIn("pub fn a()", blocks[0][1])

    def test_primer_and_std_card_pass_all_checks(self):
        self.assertTrue(PRIMER_PATH.exists(), f"Missing {PRIMER_PATH}")
        self.assertTrue(STD_CARD_PATH.exists(), f"Missing {STD_CARD_PATH}")
        errors = cpb.check_primer(PRIMER_PATH, STD_CARD_PATH, GRAMMAR_PATH)
        self.assertEqual(errors, [], "\n".join(errors))


if __name__ == "__main__":
    unittest.main()
```

- [ ] **Step 2: Run test to verify it fails**

Run: `python3 -m unittest discover -s tools/tests -p "test_primer_budget.py" -v`
Expected: FAIL with `ModuleNotFoundError: No module named 'check_primer_budget'`.

- [ ] **Step 3: Implement `tools/check_primer_budget.py`**

Create `tools/check_primer_budget.py`:

```python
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
```

- [ ] **Step 4: Write `spec/ai-primer.md` (≤ 4,500 tokens target, ≤ 6,000 hard cap)**

Create `spec/ai-primer.md`:

```markdown
# Faro Language Primer (`faro spec --ai`)

Faro is a memory-safe, zero-GC, zero-lifetime-annotation systems-to-application language. One canonical way to write every construct. No macros, no operator overloading, no `null`, no implicit conversions.

## 1. Reserved Keywords (41)

- Declarations: `mod` `pub` `use` `fn` `struct` `enum` `trait` `impl` `type` `const` `static` `extern` `cap`
- Bindings & Value Forms: `let` `mut` `self` `inout` `take` `unique` `view` `unsafe`
- Control Flow & Concurrency: `if` `else` `match` `for` `in` `while` `return` `break` `continue` `fail` `await`
- Capabilities, Contracts & Comptime: `uses` `with` `contract` `require` `ensure` `onfail` `invariant` `decreases` `comptime`

Primitives: `u8` `u16` `u32` `u64` `usize` `i8` `i16` `i32` `i64` `isize` `f32` `f64` `bool` `char` `Never`, `static str`, `str`, `String`.
Literals: `true`, `false`, `123`, `0xff`, `"utf8"`, `'a'`.
Built-in generics: `Option<T>`, `Shared<T>`, `Slice<T>`, `MutSlice<T>`, `Ref<T>`, `MutRef<T>`, `Vec<T>`, `Map<K, V>`, `Store<T>`, `Handle<T>`, `Signal<T>`, `Mmio<T>`, `Volatile<T>`, `Atomic<T>`, `Ptr<T>`, `MutPtr<T>`.
Predeclared names (cannot be shadowed): `old`, `forall`, `exists`, `result`, `err`, `Self`, `size_of`, `align_of`, `Some`, `None`, `Ok`, `Err`, `assert`.
Closed attributes: `@packed`, `@align(N)`, `@repr(C)`, `@section("...")`, `@export("C")`, `@interrupt`, `@panic_handler`, `@verify`, `@test`.

## 2. Syntax Rules (LL(1) Canonical Core)

- **Statements** end at newlines (or `;` on one line). No trailing semicolons needed.
- **Dot everywhere**: module paths, static methods, and enum variants all use `.` (never `::`): `Vec.new()`, `LedgerErr.Frozen`, `use std.io`.
- **Struct construction** uses call syntax with named args (never `{}`): `Account(id: 1, balance: 0)`.
- **No turbofish in expressions**: annotate the binding instead: `let v: Vec<u8> = Vec.new()`.
- **No implicit numeric conversion**: call `u64.from_u32(x)`. Integer/string literals type-check by expected type.
- **No string `+`**: use `String.fmt("x={}", [n.to_string()])` or `String.concat([a, b])`.
- **Function types as return types**: parenthesize if returning a `fn` type: `-> (fn(u32) -> u32)`.
- **Closed `pub` fields**: `pub` struct fields are read-only outside their defining module; cross-module mutation must go through methods.
- **Explicit `pub` signatures**: `pub` items must declare full types, error sets, and `uses`. Private `fn`s declare param/return types and **omit** `uses` (inferred per module).

## 3. Value Forms & Copy / Move Rules

| Form | Types | Copy / Move Rule |
| :--- | :--- | :--- |
| `trivial` | scalars, `static str`, `Handle<T>`, `Signal<T>`, structs/enums of trivial fields | Implicit bitwise copy (always free). |
| `shared` | `Shared<T>`, `String`, composites of trivial+shared | Implicit copy = RC +1. **Allowed only when `Alloc` is available.** Without `Alloc`, read-only borrow only. |
| `owned` | `Vec<T>`, `Map<K, V>`, `Store<T>`, composites containing them | Never implicitly copied. Moved at last use; otherwise `E_USE_AFTER_MOVE`. Call `.copy()` explicitly (requires `Alloc`). |
| `unique` | `unique struct` (and structs/generics containing one) | Never copied. Path-sensitive linear: **must** be consumed on normal exit (`E_UNIQUE_NOT_CONSUMED`), auto-`discard`ed on `fail`/`?`/cancel. |
| `view` | `view struct`, `str`, `Slice<T>`, `MutSlice<T>`, `Ref<T>`, `MutRef<T>`, non-escaping closures | Second-class borrows. Read-only views copy freely; mutable views (`MutSlice`/`MutRef`) never copy. |

**Implicit copy NEVER allocates and NEVER deep-copies.**

## 4. Parameter Conventions, Exclusivity & Views

- `x: T` (default): read-only borrow, zero copy, freezes caller binding during call.
- `inout x: T`: exclusive mutable borrow. **Caller MUST write `inout`** at the call site: `debit(inout acc, 100)`. Method receiver `inout self` requires a `let mut` receiver (no call-site keyword).
- `take x: T`: moves ownership into callee. **Caller does NOT write `take`.**
- **Exclusivity**: never pass the same root place as `inout` alongside another borrow of that root (`swap(inout v[i], inout v[j])` is rejected; use `v.swap(i, j)`).
- **Indexing non-copy elements**: `let x = v[i]` fails for `owned`/`unique` elements; use `v.at(i)` (view), `v[i].copy()`, or `v.take_at(i)`.
- **Built-in `for`**: `for x in xs` binds read-only views/copies; `for inout x in xs` binds exclusive mutable elements.

### Second-Class Views (Zero Lifetime Annotations)

- Views **may** be locals, parameters, fields of a `view struct`, captured by non-escaping closures, or live across `.await`.
- Views **may not** be stored in a non-`view` struct/enum (`E_VIEW_IN_NON_VIEW`), `Shared<T>`, `Vec<T>`, `Store<T>`, `static`, or escaping closures.
- Exception: `static str` and `static Slice<T>` are `trivial` and storable anywhere (`static str` coerces to `str`).
- **Content-Origin Derivation Rule** (when returning a view):
  1. A returned view derives from all borrowed arguments (`x` and `inout x`).
  2. If an argument is itself a `view` type, the returned view derives from that argument's **content origin**, NOT from the view variable itself (so a `view struct Lexer` can advance via `inout self` while callers keep previously yielded `Word` views!).
  3. Returning a reference to a `view` parameter's own storage is forbidden (`E_VIEW_SELF_REF`).
  4. Mutable views (`MutRef`/`MutSlice`) returned from `inout self` derive from `self` itself (at most one active mutable view).

```faro
pub view struct Lexer {
    src: str,
    pos: usize,
}

impl Lexer {
    pub fn next_word(inout self) -> Option<str> {
        let start = self.pos
        while self.pos < self.src.len() && self.src.byte_at(self.pos) != 0x20 {
            self.pos = self.pos + 1
        }
        if self.pos == start { return None }
        return Some(self.src.slice(start, self.pos))
    }
}
```

## 5. Shared Data, Graphs & UI State

- `Shared<T>` requires `T` to be **deeply immutable** (no `unique`, `view`, `Atomic`, or locks) — reference cycles are impossible. Update via `Shared.update(s, |inout v| ...)` (in-place when RC == 1).
- **Mutable graphs & cycles**: use `Store<T>` + `Handle<T>` (64-bit generational handle, `trivial`, `Sendable`). `store.get(h)` returns `Option<Ref<T>>`; `store.get_mut(h)` returns `Option<MutRef<T>>`.
- **UI reactive state**: `Signal<T>` is `trivial` (non-`Sendable`), accessed via `Ui.read(sig)`, `Ui.try_read(sig)`, `Ui.set(sig, v)`, `Ui.update(sig, |v| ...)`.
- **Escaping closures** (`take f: fn(...) uses [...]`) cannot capture borrows; captured `trivial`/`shared` values copy, `owned` values move at last use. Capabilities of a closure are resolved at its **call site**.

## 6. Capabilities (`cap` / `uses` / `with`)

- **Structural** (`Alloc`, `Async`): **never encapsulated** by `with`; must propagate up `uses [...]`.
- **Environment** (`Clock`, `Fs`, `Net`, `Ui`, `Global`, user `cap`): encapsulated via `with { Cap: impl_val } { ... }` (or `with { Cap: inout v }` if any op takes `inout self`).
- **Privileged** (`Hardware`, `RawMem`, `Ffi`): encapsulable via `with`, and raw operations also require `unsafe { ... }`.
- `pub fn` without `uses` is **pure** (no external effects).
- Capability polymorphism: `pub fn map<T, U, cap C>(xs: Slice<T>, f: fn(T) -> U uses [C]) -> Vec<U> uses [Alloc, C]`.
- Capability alias: `pub cap Backend = [Alloc, Async, Db]`.
- Entry roots: `main` gets `[Alloc, Async, Clock, Fs, Net, Global, RawMem, Ffi]`; `@test` gets `[Alloc, Async, Global]` (bind fakes with `with`); bare-metal `@export`/`@interrupt`/`@panic_handler` get `[Hardware, Global, RawMem, Ffi]`.

## 7. Errors, Contracts & Async

- **Error sets**: `-> T ! E1 | E2` (enums only). Return value with `return v`, error with `fail e`.
- `?` propagates only when callee's error set is a **subset** of caller's (no implicit conversion). Handle exhaustively with `match r { Ok(v) => ..., Err(E1.A) => ... }`.
- **Traps/panics** (overflow, div-by-zero, OOB, contract violation, `assert`): unrecoverable abort (`@panic_handler` on bare metal).
- **Contracts**: `contract { require ... ensure ... onfail ... }` before function body; `invariant ...` in `struct`; `invariant ... decreases ...` on `while`. Contract expressions must be pure; `old(e)` requires implicitly copyable `e`.
- **Async**: no `async` keyword; functions with `uses [Async]` must be called with immediate `.await` (futures are not first-class values) or spawned inside `task.scope(|s| { ... }).await`.

```faro
pub enum ParseErr { Empty, BadDigit }

pub fn parse_first(input: str) -> u64 ! ParseErr
contract {
    require !input.is_empty()
} {
    if input.len() == 0 { fail ParseErr.Empty }
    return match input.parse_u64() {
        Some(n) => n,
        None => fail ParseErr.BadDigit,
    }
}
```

## 8. Rust "False Friends" Quick Table

| Don't write (Rust) | Write (Faro) |
| :--- | :--- |
| `&x`, `&mut x` | `x` (default read borrow) / `inout x` (param AND call site) |
| `'a`, `&'a T` | delete lifetimes; use `view struct` / `str` / `Slice<T>` |
| `x.clone()` | `x.copy()` (only for `owned`, needs `Alloc`) |
| `Result<T, E>`, `return Err(e)` | `T ! E`, `fail e` |
| `Foo { a: 1 }` | `Foo(a: 1)` |
| `Type::method()`, `Enum::Var` | `Type.method()`, `Enum.Var` |
| `Vec::<u8>::new()` | `let v: Vec<u8> = Vec.new()` |
| `format!()`, `vec![]`, `println!()` | no macros: `String.fmt(...)`, `Vec.new()` |
| `a + b` (strings) | `String.fmt("{}{}", [a, b])` or `String.concat([a, b])` |
| `async fn f()` | `fn f() uses [Async]` + immediate `.await` |
| `x as u64` | `u64.from_u32(x)` |
| `impl Trait` / `dyn Trait` | generics `<T: Bound>` / `enum` or `cap` |
```

- [ ] **Step 5: Write `spec/ai-std-card.md` (≤ 1,500 tokens)**

Create `spec/ai-std-card.md`:

```markdown
# Faro Phase 0a Minimal Std Reference Card

This card lists all built-in types, capabilities, and methods available in Phase 0a (matching `spec/std/phase0a_prelude.faro`).

## Text (`str` view, `String` shared)
- `str`: `.len() -> usize`, `.is_empty() -> bool`, `.byte_at(i: usize) -> u8`, `.slice(start: usize, end: usize) -> str`, `.bytes() -> Slice<u8>`, `.starts_with(prefix: str) -> bool`, `.ends_with(suffix: str) -> bool`, `.trim() -> str`, `.eq(other: str) -> bool`, `.parse_u64() -> Option<u64>`, `.parse_i64() -> Option<i64>`, `.to_string() -> String uses [Alloc]`
- `String`: `String.new() -> String uses [Alloc]`, `.len() -> usize`, `.is_empty() -> bool`, `.as_str() -> str`, `String.fmt(tmpl: static str, args: Slice<String>) -> String uses [Alloc]`, `String.concat(parts: Slice<str>) -> String uses [Alloc]`

## Slices & Views (`Slice<T>`, `MutSlice<T>`, `Ref<T>`, `MutRef<T>`)
- `Slice<T>`: `Slice.empty()`, `.len() -> usize`, `.is_empty() -> bool`, `.at(i: usize) -> Ref<T>`, `.slice(start: usize, end: usize) -> Slice<T>`
- `MutSlice<T>`: `.len() -> usize`, `.is_empty() -> bool`, `.at(i: usize) -> Ref<T>`, `.at_mut(inout self, i: usize) -> MutRef<T>`, `.swap(inout self, i: usize, j: usize)`, `.as_slice() -> Slice<T>`

## Containers (`Vec<T>`, `Map<K, V>` — `owned`)
- `Vec<T>`: `Vec.new() uses [Alloc]`, `Vec.with_capacity(cap) uses [Alloc]`, `.len()`, `.is_empty()`, `.push(inout self, take v) uses [Alloc]`, `.try_push(inout self, take v) -> () ! AllocErr uses [Alloc]`, `.pop(inout self) -> Option<T>`, `.at(i) -> Ref<T>`, `.at_mut(inout self, i) -> MutRef<T>`, `.take_at(inout self, i) -> T`, `.swap(inout self, i, j)`, `.clear(inout self)`, `.as_slice() -> Slice<T>`, `.as_mut_slice(inout self) -> MutSlice<T>`, `.copy() -> Vec<T> uses [Alloc]`
- `Map<K, V>`: `Map.new() uses [Alloc]`, `.len()`, `.is_empty()`, `.contains(k) -> bool`, `.get(k) -> Option<Ref<V>>`, `.insert(inout self, take k, take v) -> Option<V> uses [Alloc]`, `.remove(inout self, k) -> Option<V>`, `.copy() -> Map<K, V> uses [Alloc]`

## Shared & Graph Store (`Shared<T>`, `Store<T>`, `Handle<T>`)
- `Shared<T>`: `Shared.new(take v) uses [Alloc]`, `Shared.try_new(take v) -> Shared<T> ! AllocErr uses [Alloc]`, `.get() -> Ref<T>`, `Shared.update(take s, f: fn(inout T)) -> Shared<T> uses [Alloc]`
- `Store<T>`: `Store.new() uses [Alloc]`, `.len()`, `.is_empty()`, `.insert(inout self, take v) -> Handle<T> uses [Alloc]`, `.get(h) -> Option<Ref<T>>`, `.get_mut(inout self, h) -> Option<MutRef<T>>`, `.contains(h) -> bool`, `.remove(inout self, h) -> Option<T>`, `.handles() -> Vec<Handle<T>> uses [Alloc]`

## UI Capability & Views (`Signal<T>`, `Ui`, `ui.*`)
- `Ui`: `Ui.signal(initial: T) -> Signal<T> uses [Alloc]`, `Ui.read(sig) -> T`, `Ui.try_read(sig) -> Option<T>`, `Ui.set(sig, v)`, `Ui.update(sig, f: fn(T) -> T)`, `Ui.dispose(sig)`
- `ui`: `ui.text(String) -> View`, `ui.vstack(gap: u32, take children: Vec<View>) -> View`, `ui.hstack(gap: u32, take children: Vec<View>) -> View`, `ui.button(label: String, take on_click: fn() uses [Ui]) -> View`, `ui.input(value: String, take on_change: fn(String) uses [Ui]) -> View`, `ui.checkbox(checked: bool, take on_toggle: fn(bool) uses [Ui]) -> View` (all `uses [Alloc]`)

## Systems (`Clock`, `Atomic<T>`, `Mmio<T>`, `Volatile<T>`, `Hardware`)
- `Clock.now() -> u64`
- `Atomic<T>`: `Atomic.new(v)`, `.load(Ordering)`, `.store(v, Ordering)`, `.fetch_add(delta, Ordering) -> T`
- `Hardware.map<T>(addr: usize) -> Mmio<T>`, `Hardware.asm(instr: static str)` (both require `unsafe` + `uses [Hardware]`)
- `Volatile<T>`: `.read() -> T uses [Hardware]`, `.write(v) uses [Hardware]`
```

- [ ] **Step 6: Run all verification scripts and full unit test suite**

Run: `python3 tools/check_primer_budget.py && python3 -m unittest discover -s tools/tests -v`
Expected:
- `tools/check_primer_budget.py` prints `OK: spec/ai-primer.md (~... tokens <= 6000), spec/ai-std-card.md (~... tokens <= 1500), all 41 keywords present, all embedded Faro blocks parse cleanly.`
- All unit tests across `test_ll1_check.py`, `test_grammar_smoke.py`, and `test_primer_budget.py` PASS (0 failures, 0 errors).

- [ ] **Step 7: Commit**

```bash
git add spec/ai-primer.md spec/ai-std-card.md tools/check_primer_budget.py tools/tests/test_primer_budget.py
git commit -m "feat(spec): add token-budgeted AI primer, Phase 0a std card, and verifier"
```

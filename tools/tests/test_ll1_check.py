import io
import json
import sys
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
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

    def test_detects_unproductive_direct_left_recursion(self):
        src = """
        a = a 'x' ;
        """
        g = ll1_check.parse_grammar(src)
        _, conflicts = ll1_check.build_ll1_table(g)
        self.assertTrue(any("Left recursion" in c and "a -> a" in c for c in conflicts), conflicts)
        self.assertTrue(any("Unproductive" in c and "a" in c for c in conflicts), conflicts)

    def test_detects_unproductive_indirect_left_recursion(self):
        src = """
        a = b 'x' ;
        b = a 'y' ;
        """
        g = ll1_check.parse_grammar(src)
        _, conflicts = ll1_check.build_ll1_table(g)
        self.assertTrue(any("Left recursion" in c and "a -> b -> a" in c for c in conflicts), conflicts)
        self.assertTrue(any("Unproductive" in c and "a" in c for c in conflicts), conflicts)
        self.assertTrue(any("Unproductive" in c and "b" in c for c in conflicts), conflicts)

    def test_detects_nullable_prefix_indirect_left_recursion(self):
        src = """
        a = opt b 'x' ;
        opt = EMPTY ;
        b = a 'y' | 'z' ;
        """
        g = ll1_check.parse_grammar(src)
        _, conflicts = ll1_check.build_ll1_table(g)
        self.assertTrue(any("Left recursion" in c and "a -> b -> a" in c for c in conflicts), conflicts)

    def test_detects_unreachable_nonterminal(self):
        src = """
        start = IDENT ;
        dead = INT_LIT ;
        """
        g = ll1_check.parse_grammar(src)
        _, conflicts = ll1_check.build_ll1_table(g)
        self.assertTrue(any("Unreachable" in c and "dead" in c for c in conflicts), conflicts)

    def test_detects_follow_follow_conflict(self):
        src = """
        start = opt 'z' ;
        opt = b | c ;
        b = EMPTY ;
        c = EMPTY ;
        """
        g = ll1_check.parse_grammar(src)
        _, conflicts = ll1_check.build_ll1_table(g)
        self.assertTrue(any("FOLLOW/FOLLOW" in c and "opt" in c and "'z'" in c for c in conflicts), conflicts)

    def test_rejects_non_alone_empty_both_orders(self):
        for src in (
            "rule = 'x' EMPTY ;\n",
            "rule = EMPTY 'x' ;\n",
        ):
            with self.subTest(src=src.strip()):
                with self.assertRaises(ValueError) as ctx:
                    ll1_check.parse_grammar(src)
                self.assertIn("EMPTY", str(ctx.exception))

    def test_cli_main_exit_codes_and_dump_table(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)

            valid = tmp_path / "valid.ebnf"
            valid.write_text("start = IDENT tail ;\ntail = '+' IDENT | EMPTY ;\n", encoding="utf-8")

            stdout = io.StringIO()
            stderr = io.StringIO()
            with redirect_stdout(stdout), redirect_stderr(stderr):
                rc = ll1_check.main([str(valid)])
            self.assertEqual(rc, 0)
            self.assertIn("OK:", stdout.getvalue())
            self.assertEqual(stderr.getvalue(), "")

            stdout = io.StringIO()
            stderr = io.StringIO()
            with redirect_stdout(stdout), redirect_stderr(stderr):
                rc = ll1_check.main([str(valid), "--dump-table"])
            self.assertEqual(rc, 0)
            dumped = json.loads(stdout.getvalue())
            self.assertEqual(dumped["start :: IDENT"], ["IDENT", "tail"])
            self.assertEqual(dumped["tail :: EOF"], [])

            conflict = tmp_path / "conflict.ebnf"
            conflict.write_text("start = IDENT 'a' | IDENT 'b' ;\n", encoding="utf-8")
            stdout = io.StringIO()
            stderr = io.StringIO()
            with redirect_stdout(stdout), redirect_stderr(stderr):
                rc = ll1_check.main([str(conflict)])
            self.assertEqual(rc, 1)
            self.assertIn("FAIL:", stderr.getvalue())

            invalid = tmp_path / "invalid.ebnf"
            invalid.write_text("start = EMPTY 'x' ;\n", encoding="utf-8")
            stdout = io.StringIO()
            stderr = io.StringIO()
            with redirect_stdout(stdout), redirect_stderr(stderr):
                rc = ll1_check.main([str(invalid)])
            self.assertEqual(rc, 1)
            self.assertIn("ERROR:", stderr.getvalue())

            missing = tmp_path / "does_not_exist.ebnf"
            stdout = io.StringIO()
            stderr = io.StringIO()
            with redirect_stdout(stdout), redirect_stderr(stderr):
                rc = ll1_check.main([str(missing)])
            self.assertEqual(rc, 1)
            self.assertIn("ERROR:", stderr.getvalue())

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


if __name__ == "__main__":
    unittest.main()

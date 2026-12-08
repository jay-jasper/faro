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

import contextlib
import io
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

    def test_lexer_suppresses_semi_before_uses(self):
        cases = [
            ("fn_uses.faro", "pub fn f() -> u64\nuses [Alloc] { return 1 }\n"),
            ("impl_uses.faro", "impl Db for PgPool\nuses [Net] { fn ping(self) {} }\n"),
        ]
        for filename, src in cases:
            with self.subTest(filename=filename):
                self.parser.parse(src, filename)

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

    def test_lexical_errors_include_filename_and_position(self):
        cases = [
            ("unexpected.faro", "fn f() { let x = $ }\n", "unexpected.faro:1:18:"),
            ("unterm_str.faro", 'fn f() { let s = "abc\n}\n', "unterm_str.faro:1:18:"),
            ("lifetime.faro", "fn f(x: 'a) {}\n", "lifetime.faro:1:9:"),
            (
                "unterm_comment.faro",
                "fn f() {}\n  /* outer\n  /* inner */\nstill open",
                "unterm_comment.faro:2:3:",
            ),
        ]
        for filename, src, expected_prefix in cases:
            with self.subTest(filename=filename):
                with self.assertRaises(smoke.ParseError) as ctx:
                    self.parser.parse(src, filename)
                self.assertIn(expected_prefix, str(ctx.exception))

    def test_nested_block_comments_succeed(self):
        src = "/* outer /* inner */ still comment */\npub fn f() -> u64 { return 1 }\n"
        self.parser.parse(src, "nested_comment.faro")

    def test_cli_main_exit_codes(self):
        out = io.StringIO()
        err = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            rc_ok = smoke.main([str(VALID_DIR / "01_ledger_contract.faro")])
        self.assertEqual(rc_ok, 0)
        self.assertIn("OK", out.getvalue())

        out = io.StringIO()
        err = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            rc_fail = smoke.main([str(INVALID_DIR / "01_rust_ref_borrow.faro")])
        self.assertEqual(rc_fail, 1)
        self.assertIn("FAIL", err.getvalue())

    def test_phase0a_prelude_parses(self):
        prelude = REPO_ROOT / "spec" / "std" / "phase0a_prelude.faro"
        self.assertTrue(prelude.exists(), f"Missing {prelude}")
        self.parser.parse(prelude.read_text(encoding="utf-8"), str(prelude))


if __name__ == "__main__":
    unittest.main()

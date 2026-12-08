import contextlib
import io
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import check_primer_budget as cpb
import grammar_parse_smoke as smoke

REPO_ROOT = Path(__file__).resolve().parents[2]
PRIMER_PATH = REPO_ROOT / "spec" / "ai-primer.md"
STD_CARD_PATH = REPO_ROOT / "spec" / "ai-std-card.md"
GRAMMAR_PATH = REPO_ROOT / "spec" / "grammar" / "faro.ebnf"


def _all_keywords_markdown() -> str:
    return " ".join(f"`{kw}`" for kw in sorted(smoke.KEYWORDS))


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

    def test_check_primer_catches_over_budget_primer_and_std_card(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_dir = Path(tmp)
            primer = tmp_dir / "primer.md"
            std_card = tmp_dir / "std.md"

            huge_prose = "word " * 7000
            primer.write_text(
                f"{_all_keywords_markdown()}\n{huge_prose}\n```faro\npub fn ok() {{}}\n```\n",
                encoding="utf-8",
            )
            std_card.write_text("word " * 2000, encoding="utf-8")

            errors = cpb.check_primer(primer, std_card, GRAMMAR_PATH)
            self.assertTrue(
                any("exceeds hard cap 6000" in e for e in errors),
                f"Expected primer cap error, got: {errors}",
            )
            self.assertTrue(
                any("exceeds hard cap 1500" in e for e in errors),
                f"Expected std card cap error, got: {errors}",
            )

    def test_check_primer_catches_missing_keywords(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_dir = Path(tmp)
            primer = tmp_dir / "primer.md"
            std_card = tmp_dir / "std.md"

            primer.write_text(
                "`fn` `pub`\n```faro\npub fn ok() {}\n```\n",
                encoding="utf-8",
            )
            std_card.write_text("# Std\n", encoding="utf-8")

            errors = cpb.check_primer(primer, std_card, GRAMMAR_PATH)
            self.assertTrue(
                any("missing keyword(s) in backticks" in e for e in errors),
                f"Expected missing keyword error, got: {errors}",
            )
            self.assertTrue(any("`uses`" in e or "uses" in e for e in errors))

    def test_check_primer_catches_invalid_and_missing_faro_blocks(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_dir = Path(tmp)
            primer = tmp_dir / "primer.md"
            std_card = tmp_dir / "std.md"
            std_card.write_text("# Std\n", encoding="utf-8")

            # Missing faro block
            primer.write_text(f"{_all_keywords_markdown()}\n", encoding="utf-8")
            errors_no_block = cpb.check_primer(primer, std_card, GRAMMAR_PATH)
            self.assertTrue(
                any("expected at least one ```faro``` code example" in e for e in errors_no_block),
                f"Expected missing block error, got: {errors_no_block}",
            )

            # Invalid faro block (Rust-style &x borrow)
            primer.write_text(
                f"{_all_keywords_markdown()}\n```faro\npub fn bad(&x: &u32) {{}}\n```\n",
                encoding="utf-8",
            )
            errors_bad_block = cpb.check_primer(primer, std_card, GRAMMAR_PATH)
            self.assertTrue(
                any("Invalid Faro snippet" in e for e in errors_bad_block),
                f"Expected invalid snippet error, got: {errors_bad_block}",
            )

    def test_cli_main_exit_codes(self):
        out = io.StringIO()
        err = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            rc_ok = cpb.main(
                [
                    "--primer",
                    str(PRIMER_PATH),
                    "--std-card",
                    str(STD_CARD_PATH),
                    "--grammar",
                    str(GRAMMAR_PATH),
                ]
            )
        self.assertEqual(rc_ok, 0)
        self.assertIn("OK:", out.getvalue())
        self.assertEqual(err.getvalue(), "")

        with tempfile.TemporaryDirectory() as tmp:
            bad_primer = Path(tmp) / "bad_primer.md"
            bad_primer.write_text("```faro\npub fn bad(&x: &u32) {}\n```\n", encoding="utf-8")
            out = io.StringIO()
            err = io.StringIO()
            with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                rc_fail = cpb.main(
                    [
                        "--primer",
                        str(bad_primer),
                        "--std-card",
                        str(STD_CARD_PATH),
                        "--grammar",
                        str(GRAMMAR_PATH),
                    ]
                )
            self.assertEqual(rc_fail, 1)
            self.assertIn("FAIL:", err.getvalue())
            self.assertEqual(out.getvalue(), "")


if __name__ == "__main__":
    unittest.main()

import json
import os
import subprocess
import sys
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

REPO_ROOT = Path(__file__).resolve().parents[2]
MANIFEST_PATH = REPO_ROOT / "bench" / "phase0a" / "manifest.json"
PHASE0A_DIR = REPO_ROOT / "bench" / "phase0a"
RUST_BASELINE_DIR = PHASE0A_DIR / "rust_baseline"

from phase0a.checker import (
    CheckOutcome,
    check_compliance,
    check_faro_source,
    check_rust_source,
    ensure_faro_binary,
    strip_comments_and_strings,
)
from phase0a.workarounds import WorkaroundFinding, detect_workarounds


def _load_manifest() -> dict:
    return json.loads(MANIFEST_PATH.read_text(encoding="utf-8"))


def _problem_by_id(problem_id: str) -> dict:
    manifest = _load_manifest()
    for prob in manifest["problems"]:
        if prob["id"] == problem_id:
            return prob
    raise KeyError(f"Unknown problem id: {problem_id}")


class TestStripCommentsAndStrings(unittest.TestCase):
    def test_strips_comments_nested_blocks_and_strings_preserving_newlines(self):
        src = (
            'let a = "hello unsafe uses [Alloc] /* not a comment */"\n'
            '// line comment with unsafe and pub fn fake()\n'
            '/* outer /* nested unsafe */ still comment\n'
            '   line 2 of comment */\n'
            'pub fn real() -> usize { return 1 }\n'
        )
        stripped = strip_comments_and_strings(src)
        self.assertEqual(stripped.count("\n"), src.count("\n"))
        self.assertNotIn("unsafe", stripped)
        self.assertNotIn("Alloc", stripped)
        self.assertNotIn("fake", stripped)
        self.assertIn("pub fn real()", stripped)

    def test_handles_rust_char_literals_and_lifetimes(self):
        src = (
            "pub struct Tok<'a> { pub s: &'a str }\n"
            "fn f(b: u8, c: char) -> bool {\n"
            "    let raw = r#\"unsafe \"quoted\" uses [Alloc]\"#;\n"
            "    let esc = \"\\\"unsafe\\\"\";\n"
            "    b == b'\"' || b == b'\\\\' || b == b'\\'' || c == '\\'' || c == '/'\n"
            "}\n"
            "pub fn ok() -> usize { 42 }\n"
        )
        stripped = strip_comments_and_strings(src)
        self.assertIn("pub struct Tok<'a>", stripped)
        self.assertNotIn("unsafe", stripped)
        self.assertNotIn("Alloc", stripped)
        self.assertIn("pub fn ok()", stripped)


class TestCheckCompliance(unittest.TestCase):
    def test_all_reference_solutions_pass_manifest_compliance(self):
        manifest = _load_manifest()
        for prob in manifest["problems"]:
            faro_src = (PHASE0A_DIR / prob["faro_reference"]).read_text(encoding="utf-8")
            faro_errs = check_compliance(faro_src, "faro", prob["faro_compliance"])
            self.assertEqual(
                faro_errs,
                [],
                f"{prob['id']} Faro reference failed compliance: {faro_errs}",
            )

            rust_src = (PHASE0A_DIR / prob["rust_reference"]).read_text(encoding="utf-8")
            rust_errs = check_compliance(rust_src, "rust", prob["rust_compliance"])
            self.assertEqual(
                rust_errs,
                [],
                f"{prob['id']} Rust reference failed compliance: {rust_errs}",
            )

    def test_missing_type_fn_view_struct_and_forbidden_cap_unsafe(self):
        src = (
            "// pub view struct KvToken {}\n"
            'const MSG: str = "pub fn first_and_last_tokens() unsafe uses [Alloc]"\n'
            "pub struct KvToken {\n"
            "    pub key: str,\n"
            "}\n"
            "impl KvToken {\n"
            "    fn hidden() {}\n"
            "}\n"
            "pub fn helper() uses [Ui, Alloc] {\n"
            "    unsafe { }\n"
            "}\n"
        )
        compliance = {
            "required_types": ["KvLexer", "KvToken"],
            "required_fns": ["KvLexer.new", "first_and_last_tokens"],
            "require_view_struct": True,
            "forbid_caps": ["Alloc"],
            "forbid_unsafe": True,
        }
        errs = check_compliance(src, "faro", compliance)
        joined = "\n".join(errs)
        self.assertIn("KvLexer", joined)
        self.assertNotIn("Missing required pub type: KvToken", joined)
        self.assertIn("KvLexer.new", joined)
        self.assertIn("first_and_last_tokens", joined)
        self.assertIn("view struct", joined)
        self.assertIn("Alloc", joined)
        self.assertIn("unsafe", joined)

    def test_comments_and_strings_do_not_trigger_false_positives_or_negatives(self):
        clean_src = (
            '// Do not use unsafe or uses [Alloc] here\n'
            'pub view struct Header { pub name: str, pub value: str }\n'
            'pub enum HeaderErr { Empty }\n'
            'pub fn parse_header_line(line: str) -> Header ! HeaderErr {\n'
            '    let note = "unsafe uses [Alloc]"\n'
            '    return Header(name: line, value: note)\n'
            '}\n'
            'pub fn find_header_value(block: str, target_name: str) -> Option<str> {\n'
            '    return None\n'
            '}\n'
        )
        compliance = _problem_by_id("p03_http_header_parser")["faro_compliance"]
        self.assertEqual(check_compliance(clean_src, "faro", compliance), [])

    def test_cap_alias_expansion_catches_forbid_caps_and_cycles(self):
        src = (
            "cap MyMem = [Alloc]\n"
            "pub cap AppCaps = [MyMem, Ui]\n"
            "cap CycleA = [CycleB]\n"
            "cap CycleB = [CycleA]\n"
            "pub fn helper() uses [AppCaps, CycleA] {\n"
            "}\n"
        )
        errs = check_compliance(src, "faro", {"forbid_caps": ["Alloc"]})
        self.assertEqual(
            errs,
            ["Forbidden capability `Alloc` used in `uses [...]` clause"],
        )

    def test_forbid_alloc_on_rust_parsers(self):
        manifest = _load_manifest()
        parser_probs = [p for p in manifest["problems"] if p["category"] == "parsers"]
        self.assertEqual(len(parser_probs), 5)
        for prob in parser_probs:
            self.assertTrue(
                prob["rust_compliance"].get("forbid_alloc"),
                f"{prob['id']} missing forbid_alloc",
            )

        bad_snippets = [
            "pub fn f() -> Vec<u8> { Vec::new() }",
            "pub fn f() -> String { String::new() }",
            "pub fn f() -> Box<u8> { Box::new(1) }",
            "pub fn f() -> Rc<u8> { Rc::new(1) }",
            "pub fn f() -> Arc<u8> { Arc::new(1) }",
            "pub fn f() { let _ = vec![1, 2]; }",
            "pub fn f() { let _ = format!(\"x\"); }",
            "pub fn f(s: &str) { let _ = s.to_string(); }",
            "pub fn f(s: &str) { let _ = s.to_owned(); }",
            "pub fn f(s: &str) { let _ = s.clone(); }",
        ]
        for snippet in bad_snippets:
            errs = check_compliance(snippet, "rust", {"forbid_alloc": True})
            self.assertTrue(errs, f"Expected forbid_alloc error for: {snippet}")

    def test_impl_with_where_clause_and_fn_arrow_in_generics(self):
        rust_src = (
            "pub struct Wrapper<F> { f: F }\n"
            "impl<F: Fn(u8) -> u8> Wrapper<F>\n"
            "where\n"
            "    F: Copy,\n"
            "{\n"
            "    pub fn call(&self, x: u8) -> u8 { (self.f)(x) }\n"
            "}\n"
        )
        errs = check_compliance(
            rust_src,
            "rust",
            {"required_types": ["Wrapper"], "required_fns": ["Wrapper::call"]},
        )
        self.assertEqual(errs, [])

        faro_src = (
            "pub struct Wrapper<F> { f: F }\n"
            "impl<F: Fn(u8) -> u8> Wrapper<F> uses [Alloc] where F: Copy {\n"
            "    pub fn call(self, x: u8) -> u8 { return x }\n"
            "}\n"
        )
        errs_faro = check_compliance(
            faro_src,
            "faro",
            {"required_types": ["Wrapper"], "required_fns": ["Wrapper.call"]},
        )
        self.assertEqual(errs_faro, [])


class TestDetectWorkarounds(unittest.TestCase):
    def test_all_15_faro_and_15_rust_references_have_zero_workarounds(self):
        manifest = _load_manifest()
        for prob in manifest["problems"]:
            cat = prob["category"]
            faro_src = (PHASE0A_DIR / prob["faro_reference"]).read_text(encoding="utf-8")
            faro_findings = detect_workarounds(faro_src, cat, lang="faro")
            self.assertEqual(
                faro_findings,
                [],
                f"{prob['id']} Faro reference triggered workarounds: {faro_findings}",
            )

            rust_src = (PHASE0A_DIR / prob["rust_reference"]).read_text(encoding="utf-8")
            rust_findings = detect_workarounds(rust_src, cat, lang="rust")
            self.assertEqual(
                rust_findings,
                [],
                f"{prob['id']} Rust reference triggered workarounds: {rust_findings}",
            )

    def test_detects_index_bypass_view(self):
        bad_faro_tuple = (
            "pub struct SpanTok { pub start: usize, pub end: usize }\n"
            "pub fn next_span(src: str) -> Option<(usize, usize)> {\n"
            "    return Some((0, 1))\n"
            "}\n"
        )
        findings = detect_workarounds(bad_faro_tuple, "parsers", lang="faro")
        patterns = {f.pattern: f for f in findings}
        self.assertIn("index_bypass_view", patterns)
        self.assertEqual(patterns["index_bypass_view"].rule_family, "§4.4 views")

        bad_faro_usize = (
            "pub struct RawPos { pub start: usize, pub end: usize }\n"
            "pub fn next_end(src: str) -> usize {\n"
            "    return 0\n"
            "}\n"
        )
        findings2 = detect_workarounds(bad_faro_usize, "parsers", lang="faro")
        self.assertTrue(any(f.pattern == "index_bypass_view" for f in findings2))

        bad_rust_tuple = (
            "pub fn next_span(src: &str) -> Option<(usize, usize)> {\n"
            "    Some((0, 1))\n"
            "}\n"
        )
        findings3 = detect_workarounds(bad_rust_tuple, "parsers", lang="rust")
        self.assertTrue(any(f.pattern == "index_bypass_view" for f in findings3))

        # Offset-only struct (without any str/Slice/view field) must be caught even without tuple returns
        offset_struct_only = (
            "pub struct SpanTok { pub start: usize, pub end: usize }\n"
            "pub fn next_tok(src: str) -> Option<SpanTok> {\n"
            "    return None\n"
            "}\n"
        )
        findings4 = detect_workarounds(offset_struct_only, "parsers", lang="faro")
        self.assertEqual(len(findings4), 1)
        self.assertEqual(findings4[0].pattern, "index_bypass_view")
        self.assertEqual(findings4[0].count, 1)

        # Function matching both (usize, usize) and usize fallback must not double-count
        single_fn_no_struct = (
            "pub fn next_span(src: str) -> Option<(usize, usize)> {\n"
            "    return None\n"
            "}\n"
        )
        findings5 = detect_workarounds(single_fn_no_struct, "parsers", lang="faro")
        self.assertEqual(len(findings5), 1)
        self.assertEqual(findings5[0].pattern, "index_bypass_view")
        self.assertEqual(findings5[0].count, 1)

    def test_detects_redundant_copy_via_cap_alias(self):
        aliased = (
            "cap MyMem = [Alloc]\n"
            "pub view struct Tok { pub s: str }\n"
            "pub fn parse(s: str) -> Tok uses [MyMem] {\n"
            "    return Tok(s: s)\n"
            "}\n"
        )
        findings = detect_workarounds(aliased, "parsers", lang="faro")
        self.assertEqual(len(findings), 1)
        self.assertEqual(findings[0].pattern, "redundant_copy")
        self.assertEqual(findings[0].count, 1)

    def test_detects_redundant_copy(self):
        bad_faro = (
            "pub view struct Tok { pub s: str }\n"
            "pub fn dup(s: str) -> String uses [Alloc] {\n"
            "    let a = s.to_string()\n"
            "    return a.copy()\n"
            "}\n"
        )
        findings = detect_workarounds(bad_faro, "parsers", lang="faro")
        patterns = {f.pattern: f for f in findings}
        self.assertIn("redundant_copy", patterns)
        self.assertEqual(patterns["redundant_copy"].rule_family, "§4.2/§4.4 ownership")
        self.assertGreaterEqual(patterns["redundant_copy"].count, 3)

        bad_rust = (
            "pub fn dup(s: &str) -> String {\n"
            "    s.to_string().clone()\n"
            "}\n"
        )
        findings_rs = detect_workarounds(bad_rust, "parsers", lang="rust")
        self.assertTrue(any(f.pattern == "redundant_copy" for f in findings_rs))

        for rust_alloc_snippet in (
            "pub fn f(s: &str) { let _ = s.copy(); }",
            "pub fn f(s: &str) { let _ = s.to_string(); }",
            "pub fn f(s: &str) { let _ = s.to_owned(); }",
            "pub fn f(s: &str) { let _ = s.clone(); }",
            "pub fn f() -> Vec<u8> { vec![1] }",
            "pub fn f() -> String { format!(\"a\") }",
            "pub fn f() -> Box<u8> { Box::new(1) }",
            "pub fn f() -> Rc<u8> { Rc::new(1) }",
            "pub fn f() -> Arc<u8> { Arc::new(1) }",
        ):
            alloc_findings = detect_workarounds(rust_alloc_snippet, "parsers", lang="rust")
            self.assertTrue(
                any(f.pattern == "redundant_copy" for f in alloc_findings),
                f"Expected redundant_copy for: {rust_alloc_snippet}",
            )

        # UI problems legitimately use Alloc / to_string / clone
        ok_ui = (
            "pub fn view_count(n: usize) -> String uses [Alloc] {\n"
            "    return n.to_string()\n"
            "}\n"
        )
        self.assertEqual(detect_workarounds(ok_ui, "ui", lang="faro"), [])

    def test_fn_signature_with_generic_fn_arrow_and_where_clause(self):
        bad_fn = (
            "pub fn map_span<F: Fn(u8) -> u8>(f: F) -> (usize, usize) where F: Copy {\n"
            "    return (0, 1)\n"
            "}\n"
        )
        findings = detect_workarounds(bad_fn, "parsers", lang="rust")
        self.assertTrue(any(f.pattern == "index_bypass_view" for f in findings))

        ok_where_only = (
            "pub struct ViewTok<'a, F: Fn(u8) -> u8> where F: Copy { pub s: &'a str, pub f: F }\n"
            "pub fn run_cb<F>(f: F) where F: Fn(u8) -> (usize, usize) {\n"
            "}\n"
        )
        self.assertEqual(detect_workarounds(ok_where_only, "parsers", lang="rust"), [])

    def test_detects_unsafe_escape_hatch(self):
        bad_src = (
            '// comment mentioning unsafe should be ignored\n'
            'pub fn trick() -> usize {\n'
            '    unsafe { return 1 }\n'
            '}\n'
        )
        for cat in ("parsers", "graphs", "ui"):
            findings = detect_workarounds(bad_src, cat, lang="rust")
            patterns = {f.pattern: f for f in findings}
            self.assertIn("unsafe_escape_hatch", patterns)
            self.assertEqual(patterns["unsafe_escape_hatch"].rule_family, "§5.7 safety")
            self.assertEqual(patterns["unsafe_escape_hatch"].count, 1)

    def test_detects_whole_store_clone(self):
        bad_faro = (
            "pub struct Node { pub v: u64 }\n"
            "pub fn add_node(store: Store<Node>, v: u64) -> Store<Node> uses [Alloc] {\n"
            "    let mut s2 = store.copy()\n"
            "    return s2\n"
            "}\n"
        )
        findings = detect_workarounds(bad_faro, "graphs", lang="faro")
        patterns = {f.pattern: f for f in findings}
        self.assertIn("whole_store_clone", patterns)
        self.assertEqual(patterns["whole_store_clone"].rule_family, "§4.6 Store+Handle")

        bad_rust = (
            "use crate::Store;\n"
            "pub struct Node { pub v: u64 }\n"
            "pub fn add_node(store: &Store<Node>, v: u64) -> Store<Node> {\n"
            "    store.clone()\n"
            "}\n"
        )
        findings_rs = detect_workarounds(bad_rust, "graphs", lang="rust")
        self.assertTrue(any(f.pattern == "whole_store_clone" for f in findings_rs))

        # Constructor returning Store<...> should not trigger whole_store_clone
        ctor_faro = (
            "pub struct Node { pub v: u64 }\n"
            "pub fn new_store() -> Store<Node> uses [Alloc] {\n"
            "    return Store.new()\n"
            "}\n"
        )
        self.assertEqual(detect_workarounds(ctor_faro, "graphs", lang="faro"), [])


class TestLiveCheckers(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.faro_bin = ensure_faro_binary(REPO_ROOT)

    def test_check_faro_source_pass_and_fail(self):
        prob = _problem_by_id("p01_kv_lexer")
        ok_src = (PHASE0A_DIR / prob["faro_reference"]).read_text(encoding="utf-8")
        outcome = check_faro_source(ok_src, prob, self.faro_bin)
        self.assertIsInstance(outcome, CheckOutcome)
        self.assertTrue(outcome.ok, outcome.raw_feedback)
        self.assertTrue(outcome.compiler_ok)
        self.assertEqual(outcome.compliance_errors, [])
        self.assertEqual(outcome.diagnostics, [])
        self.assertGreaterEqual(outcome.elapsed_ms, 0)

        broken_src = (
            "pub view struct KvToken { pub key: str, pub value: str }\n"
            "pub view struct KvLexer { src: str }\n"
            "impl KvLexer {\n"
            "    pub fn new(src: str) -> KvLexer { return KvLexer(src: src) }\n"
            "    pub fn next(inout self) -> Option<KvToken> { return None }\n"
            "}\n"
            'pub fn first_and_last_tokens(input: str) -> usize { return "bad" }\n'
        )
        fail_outcome = check_faro_source(broken_src, prob, self.faro_bin)
        self.assertFalse(fail_outcome.ok)
        self.assertFalse(fail_outcome.compiler_ok)
        self.assertTrue(
            any(d.get("code") == "E_TYPE_MISMATCH" for d in fail_outcome.diagnostics),
            fail_outcome.diagnostics,
        )
        self.assertIn("E_TYPE_MISMATCH", fail_outcome.raw_feedback)

    def test_check_faro_source_reports_compliance_errors_in_raw_feedback(self):
        prob = _problem_by_id("p01_kv_lexer")
        valid_but_noncompliant = "pub fn helper() -> usize { return 1 }\n"
        outcome = check_faro_source(valid_but_noncompliant, prob, self.faro_bin)
        self.assertTrue(outcome.compiler_ok)
        self.assertFalse(outcome.ok)
        self.assertTrue(len(outcome.compliance_errors) > 0)
        self.assertIn("KvLexer", outcome.raw_feedback)
        self.assertNotIn('{"ok":true', outcome.raw_feedback)

    def test_check_faro_source_handles_non_dict_and_malformed_json(self):
        prob = _problem_by_id("p01_kv_lexer")
        src = "pub fn helper() -> usize { return 1 }\n"

        for bad_stdout in ("[1, 2, 3]", "not-valid-json"):
            fake_proc = subprocess.CompletedProcess(
                args=["faro", "check", "--json", "solution.faro"],
                returncode=0,
                stdout=bad_stdout,
                stderr="",
            )
            with patch("phase0a.checker.subprocess.run", return_value=fake_proc):
                outcome = check_faro_source(src, prob, self.faro_bin)
            self.assertFalse(outcome.ok)
            self.assertFalse(outcome.compiler_ok)
            self.assertTrue(
                any(d.get("code") == "E_INTERNAL_JSON" for d in outcome.diagnostics),
                outcome.diagnostics,
            )

    def test_check_rust_source_pass_baseline_crate_and_fail(self):
        prob = _problem_by_id("p01_kv_lexer")
        ok_src = (PHASE0A_DIR / prob["rust_reference"]).read_text(encoding="utf-8")
        outcome = check_rust_source(ok_src, prob, RUST_BASELINE_DIR)
        self.assertIsInstance(outcome, CheckOutcome)
        self.assertTrue(outcome.ok, outcome.raw_feedback)
        self.assertTrue(outcome.compiler_ok)
        self.assertEqual(outcome.compliance_errors, [])
        self.assertEqual(outcome.diagnostics, [])

        g01 = _problem_by_id("g01_directed_weighted_graph")
        g01_src = (PHASE0A_DIR / g01["rust_reference"]).read_text(encoding="utf-8")
        g01_retargeted = g01_src.replace("use crate::{Handle, Store};", "use faro_rust_baseline::{Handle, Store};")
        g01_outcome = check_rust_source(g01_retargeted, g01, RUST_BASELINE_DIR)
        self.assertTrue(g01_outcome.ok, g01_outcome.raw_feedback)

        broken_rs = (
            "pub struct KvToken<'a> { pub key: &'a str, pub value: &'a str }\n"
            "pub struct KvLexer<'a> { _src: &'a str }\n"
            "impl<'a> KvLexer<'a> {\n"
            "    pub fn new(src: &'a str) -> Self { Self { _src: src } }\n"
            "    pub fn next(&mut self) -> Option<KvToken<'a>> { None }\n"
            "}\n"
            "pub fn first_and_last_tokens(_input: &str) -> usize { \"oops\" }\n"
        )
        fail_outcome = check_rust_source(broken_rs, prob, RUST_BASELINE_DIR)
        self.assertFalse(fail_outcome.ok)
        self.assertFalse(fail_outcome.compiler_ok)
        self.assertTrue(
            any(d.get("code") == "E0308" for d in fail_outcome.diagnostics),
            fail_outcome.diagnostics,
        )

    def test_check_rust_source_deny_warnings(self):
        prob = _problem_by_id("p01_kv_lexer")
        ok_src = (PHASE0A_DIR / prob["rust_reference"]).read_text(encoding="utf-8")
        warn_src = ok_src + "\nfn _unused_helper() { let unused_var = 1; }\n"

        with patch.dict(
            os.environ,
            {"RUSTFLAGS": "-D warnings", "CARGO_ENCODED_RUSTFLAGS": "-D\x1fwarnings"},
        ):
            allow_outcome = check_rust_source(
                warn_src, prob, RUST_BASELINE_DIR, deny_warnings=False
            )
            self.assertTrue(allow_outcome.ok, allow_outcome.raw_feedback)

            deny_outcome = check_rust_source(
                warn_src, prob, RUST_BASELINE_DIR, deny_warnings=True
            )
            self.assertFalse(deny_outcome.ok)
            self.assertFalse(deny_outcome.compiler_ok)
            self.assertTrue(len(deny_outcome.diagnostics) >= 1)


if __name__ == "__main__":
    unittest.main()

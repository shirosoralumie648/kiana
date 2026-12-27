"""scripts/check_ignore_reasons.py 的回归测试。"""

from contextlib import redirect_stdout
import io
from pathlib import Path
import tempfile
import unittest

import check_ignore_reasons


class IgnoreReasons(unittest.TestCase):
    def test_bare_ignore_is_red(self):
        problems = check_ignore_reasons.check_source("#[ignore]\nfn t() {}\n")
        self.assertEqual(len(problems), 1)
        self.assertEqual(problems[0][0], 1)
        self.assertIn("裸", problems[0][1])

    def test_empty_and_blank_reasons_are_red(self):
        source = '#[ignore = ""]\nfn a() {}\n#[ignore = "   "]\nfn b() {}\n'
        problems = check_ignore_reasons.check_source(source)
        self.assertEqual([line for line, _ in problems], [1, 3])

    def test_non_string_reasons_are_red(self):
        source = (
            "#[ignore = 123]\nfn a() {}\n"
            "#[ignore = true]\nfn b() {}\n"
            '#[ignore = concat!("x")]\nfn c() {}\n'
        )
        problems = check_ignore_reasons.check_source(source)
        self.assertEqual([line for line, _ in problems], [1, 3, 5])

    def test_non_empty_reasons_pass(self):
        source = (
            '#[ignore = "runs in gate-check.yml sdk-real-binary"]\nfn a() {}\n'
            '#[ignore = r#"needs a real binary"#]\nfn b() {}\n'
            '#[ignore = "reason" ]\nfn c() {}\n'
        )
        self.assertEqual(check_ignore_reasons.check_source(source), [])

    def test_multiline_attribute_passes(self):
        source = '#[ignore =\n    "why it is skipped"]\nfn a() {}\n'
        self.assertEqual(check_ignore_reasons.check_source(source), [])

    def test_comments_and_strings_are_not_flagged(self):
        source = (
            "// #[ignore]\n"
            "/* #[ignore = \"\"] */\n"
            'const TEXT: &str = "#[ignore]";\n'
            'const RAW: &str = r#"#[ignore = 1]"#;\n'
        )
        self.assertEqual(check_ignore_reasons.check_source(source), [])

    def test_macro_template_passes(self):
        source = (
            "macro_rules! skipped {\n"
            "    ($ignore:literal) => {\n"
            "        #[ignore = $ignore]\n"
            "        fn t() {}\n"
            "    };\n"
            "}\n"
        )
        self.assertEqual(check_ignore_reasons.check_source(source), [])

    def test_scan_finds_crates_and_skips_third_party_codex(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        root = Path(folder.name)
        (root / "crates" / "ok" / "src").mkdir(parents=True)
        (root / "crates" / "bad" / "src").mkdir(parents=True)
        (root / "third_party" / "codex").mkdir(parents=True)
        (root / "crates" / "ok" / "src" / "lib.rs").write_text(
            '#[ignore = "run by CI"]\nfn ok() {}\n', encoding="utf-8")
        (root / "crates" / "bad" / "src" / "lib.rs").write_text(
            "fn first() {}\n\n#[ignore]\nfn bad() {}\n", encoding="utf-8")
        (root / "third_party" / "codex" / "bad.rs").write_text(
            "#[ignore]\nfn upstream() {}\n", encoding="utf-8")
        found = check_ignore_reasons.scan(root)
        self.assertEqual([(path, line) for path, line, _ in found],
                         [("crates/bad/src/lib.rs", 3)])

    def test_main_is_red_and_prints_location(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        root = Path(folder.name)
        (root / "crates" / "bad" / "src").mkdir(parents=True)
        (root / "crates" / "bad" / "src" / "lib.rs").write_text(
            "#[ignore]\nfn bad() {}\n", encoding="utf-8")
        output = io.StringIO()
        with redirect_stdout(output):
            code = check_ignore_reasons.main(["--root", str(root)])
        self.assertEqual(code, 1)
        self.assertIn("crates/bad/src/lib.rs:1", output.getvalue())

    def test_main_is_green_for_clean_tree(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        root = Path(folder.name)
        (root / "crates" / "ok" / "src").mkdir(parents=True)
        (root / "crates" / "ok" / "src" / "lib.rs").write_text(
            '#[ignore = "run by CI"]\nfn ok() {}\n', encoding="utf-8")
        output = io.StringIO()
        with redirect_stdout(output):
            code = check_ignore_reasons.main(["--root", str(root)])
        self.assertEqual(code, 0)


if __name__ == "__main__":
    unittest.main()

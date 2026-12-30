"""scripts/check_comment_only_diff.py 的坏代码回归测试。"""

from contextlib import redirect_stderr, redirect_stdout
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

import check_comment_only_diff as guard


class CommentOnlyDiffTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.baseline = self.root / "baseline"
        self.baseline.mkdir()

    def write(self, relative, content):
        for base in (self.baseline, self.root):
            path = base / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(content, encoding="utf-8")

    def run_main(self, *options):
        output = io.StringIO()
        argv = ["check_comment_only_diff.py", "--baseline", str(self.baseline), *options]
        with patch.object(guard, "ROOT", self.root), patch.object(sys, "argv", argv), \
                redirect_stdout(output), redirect_stderr(output):
            status = guard.main()
        return status, output.getvalue()

    def test_comment_only_change_passes(self):
        self.write("src/a.rs", "// old\nlet x = 1;\n")
        (self.root / "src/a.rs").write_text("// new\nlet x = 1;\n", encoding="utf-8")
        self.assertIsNone(guard.compare_file(self.baseline / "src/a.rs", self.root / "src/a.rs"))
        status, output = self.run_main("--json")
        self.assertEqual(status, 0)
        self.assertEqual(json.loads(output), {"ok": True, "checked_rust_files": 1, "issues": []})

    def test_code_change_fails(self):
        self.write("src/a.rs", "let x = 1;\n")
        current = self.root / "src/a.rs"
        current.write_text("let x = 2;\n", encoding="utf-8")
        self.assertIn("code changed", guard.compare_file(self.baseline / "src/a.rs", current))
        status, output = self.run_main("--json")
        self.assertEqual(status, 1)
        report = json.loads(output)
        self.assertFalse(report["ok"])
        self.assertEqual([issue["path"] for issue in report["issues"]], ["src/a.rs"])

    def test_comment_markers_inside_strings_and_chars_are_code(self):
        self.write("src/a.rs", 'let s = "//"; let r = r#"//"#; let c = \'"\';\n')
        current = self.root / "src/a.rs"
        self.assertIsNone(guard.compare_file(self.baseline / "src/a.rs", current))
        for replacement in ('let s = "//x"; let r = r#"//"#; let c = \'"\';\n',
                            'let s = "//"; let r = r#"//x"#; let c = \'"\';\n',
                            'let s = "//"; let r = r#"//"#; let c = \'x\';\n'):
            with self.subTest(replacement=replacement):
                current.write_text(replacement, encoding="utf-8")
                self.assertIsNotNone(guard.compare_file(self.baseline / "src/a.rs", current))

    def test_exclude_and_missing_baseline(self):
        self.write("src/a.rs", "let x = 1;\n")
        (self.root / "src/a.rs").write_text("let x = 2;\n", encoding="utf-8")
        status, _ = self.run_main("--exclude", "src/a.rs")
        self.assertEqual(status, 0)
        status, output = self.run_main("--baseline", str(self.root / "missing"))
        self.assertEqual(status, 2)
        self.assertIn("baseline not found", output)


if __name__ == "__main__":
    unittest.main()

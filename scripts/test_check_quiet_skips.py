"""scripts/check_quiet_skips.py 的回归测试。"""

from contextlib import redirect_stdout
import io
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

import check_quiet_skips


class QuietSkips(unittest.TestCase):
    def test_only_a_passing_test_that_says_it_skipped_is_found(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        report = Path(folder.name) / "junit.xml"
        report.write_text("""<testsuites><testsuite name="x::suite">
          <testcase classname="x::suite" name="a::quiet"><system-err>note
skipping: sshd is not installed</system-err></testcase>
          <testcase classname="x::suite" name="a::loud"><system-out>skipper
{"status":"skip"}</system-out></testcase>
          <testcase classname="x::suite" name="a::ignored"><skipped/><system-out>skipping</system-out></testcase>
          <testcase classname="x::suite" name="a::red"><failure/><system-out>skipping</system-out></testcase>
        </testsuite></testsuites>""", encoding="utf-8")
        self.assertEqual(list(check_quiet_skips.quiet_skips(report)),
                         [("x::suite::a::quiet", "skipping: sshd is not installed")])

    def test_every_allowed_skip_gives_a_reason(self):
        self.assertEqual(check_quiet_skips.allowed("# note\n\nx::a  没有 工具\n"), {"x::a": "没有 工具"})
        for name, why in check_quiet_skips.allowed(check_quiet_skips.REASONS.read_text(encoding="utf-8")).items():
            self.assertRegex(name, r"^kiana-[\w-]+(::\w+)+$")
            self.assertGreater(len(why), 5, name)

    def test_unlisted_quiet_skip_makes_main_red(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        root = Path(folder.name)
        report = root / "junit.xml"
        report.write_text("""<testsuites><testsuite name="x::suite">
          <testcase classname="x::suite" name="a::quiet"><system-out>skipping: no tool</system-out></testcase>
        </testsuite></testsuites>""", encoding="utf-8")
        reasons = root / "quiet_skips.txt"
        reasons.write_text("", encoding="utf-8")
        output = io.StringIO()
        with patch.object(check_quiet_skips, "REASONS", reasons), \
                patch.object(sys, "argv", ["check_quiet_skips.py", str(report)]), \
                redirect_stdout(output):
            failed = check_quiet_skips.main()
        self.assertTrue(failed)
        self.assertIn("x::suite::a::quiet", output.getvalue())


if __name__ == "__main__":
    unittest.main()

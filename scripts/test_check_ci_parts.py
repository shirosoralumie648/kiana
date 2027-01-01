"""分给几台机器跑的测试：不漏、不重，缺一份报告就不能算过。"""

from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest
import xml.etree.ElementTree as ET

import check_tests_wired
import ci_parts
import devloop

LEFT = '<skipped message="Skipped: test is in a different partition"/>'


class Pick(unittest.TestCase):
    def test_the_parts_of_each_group_are_all_its_files_once(self):
        for name in ("gate-check.yml", "cloud.yml"):
            flow = (devloop.ROOT / ".github/workflows" / name).read_text(encoding="utf-8")
            for pattern in re.findall(r"ci_parts\.py pick '(.+?)'", flow):
                with self.subTest(pattern=pattern):
                    shares = [ci_parts.pick(pattern, f"{part}/4") for part in (1, 2, 3, 4)]
                    expected = {path for path in devloop.ROOT.glob(pattern)
                                if path.relative_to(devloop.ROOT).as_posix() not in check_tests_wired.BY_HAND}
                    self.assertGreater(len(expected), 15)
                    self.assertCountEqual([path for share in shares for path in share], expected)

    def test_long_files_end_up_on_different_machines(self):
        files = [Path(name) for name in ("test_unified_terminal.py", "test_session_commands_tui.py", "a.py", "b.py")]
        self.assertEqual(ci_parts.split(files, 2), [[files[0]], [*files[2:], files[1]]])

    def test_every_listed_time_belongs_to_a_file_that_exists(self):
        names = {Path(name).name for name in devloop.git("ls-files", "scripts", "cloud/test", root=devloop.ROOT).split()}
        self.assertEqual(set(ci_parts.SECONDS) - names, set())

    def test_a_part_that_is_empty_or_out_of_range_fails(self):
        for part in ("0/4", "5/4", "1-4", "60/60"):
            with self.subTest(part=part):
                done = subprocess.run([sys.executable, "-B", "scripts/ci_parts.py", "pick", "cloud/test/p*.test.mjs",
                                       "--part", part], cwd=devloop.ROOT, capture_output=True)
                self.assertNotEqual(done.returncode, 0)
                self.assertEqual(done.stdout, b"")


class Merge(unittest.TestCase):
    def report(self, **cases):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        body = "".join(f'<testcase name="{name}" classname="x">{inside}</testcase>' for name, inside in cases.items())
        path = Path(folder.name) / "junit.xml"
        path.write_text(f'<testsuites time="1.5"><testsuite name="x">{body}</testsuite></testsuites>', encoding="utf-8")
        return path

    def test_each_test_is_taken_from_the_part_that_ran_it(self):
        ignored = '<skipped message="Skipped: test is ignored"/>'
        merged = ci_parts.merge([self.report(a="<flakyFailure/>", b=LEFT, c=ignored),
                                 self.report(a=LEFT, b="", c=ignored)]).getroot()
        self.assertEqual({name: merged.get(name) for name in ("tests", "skipped", "failures", "errors", "time")},
                         dict(tests="3", skipped="1", failures="0", errors="0", time="3.000"))
        self.assertIsNotNone(merged.find("testsuite/testcase[@name='a']/flakyFailure"))
        self.assertIsNone(merged.find("testsuite/testcase[@name='b']/skipped"))

    def test_a_missing_repeated_or_different_part_fails(self):
        first, second = self.report(a="", b=LEFT), self.report(a=LEFT, b="")
        ci_parts.merge([first, second])
        for reports in ([first], [first, first], [first, second, second], [first, self.report(b="")],
                        [self.report(), self.report()]):
            with self.subTest(reports=len(reports)), self.assertRaises(ValueError):
                ci_parts.merge(reports)
        second.write_text("<testsuites>", encoding="utf-8")
        with self.assertRaises(ET.ParseError):
            ci_parts.merge([first, second])

    def test_a_failure_stays_a_failure(self):
        merged = ci_parts.merge([self.report(a="<failure/>", b=LEFT), self.report(a=LEFT, b="")]).getroot()
        self.assertEqual(merged.get("failures"), "1")


if __name__ == "__main__":
    unittest.main()

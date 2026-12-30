"""verify 的两份 nextest 日志只统计最终结果。"""

from pathlib import Path
import tempfile
import unittest

from verify_failures import report, summarize


class VerifyFailures(unittest.TestCase):
    def test_retries_final_replay_and_flaky(self):
        crash = "\x1b[31;1m  TRY 3 ABRT\x1b[0m [   0.663s] ( 2/10) suite_a test"
        lines = [
            "  TRY 1 ABRT [   0.610s] (────) suite_a test",
            "  TRY 2 FAIL [   0.614s] (────) suite_a test",
            "    (test aborted with signal 6 (SIGABRT))",
            "2026-12-29T19:28:07.9798136Z " + crash,
            "  TRY 1 ABRT [   0.610s] (────) suite_b test",
            "  TRY 3 FAIL [   0.279s] ( 3/10) suite_b test",
            "  TRY 1 ABRT [   0.610s] (────) suite_c test",
            "   FLAKY 2/3 [   0.610s] ( 4/10) suite_c test",
            "     Summary [   1.000s] 10 tests run: 8 passed (1 flaky), 2 failed, 0 skipped",
            crash,
        ]
        self.assertEqual(summarize(lines), "共失败 2 条，SIGABRT 崩溃 1 条，普通失败 1 条")

    def test_failures_without_abort(self):
        self.assertEqual(
            summarize(
                [
                    "        FAIL [   0.010s] (1/1) suite test",
                    "     Summary [   0.100s] 1 test run: 0 passed, 1 failed, 0 skipped",
                ]
            ),
            "共失败 1 条，SIGABRT 崩溃 0 条，普通失败 1 条",
        )

    def test_partial_logs_do_not_invent_counts(self):
        crash = "SIGABRT [ 0.1s] (1/2) suite test"
        self.assertIn("未知", summarize([]))
        self.assertNotIn("0 条", summarize(["TRY 1 FAIL [ 0.1s] (───) suite test"]))
        self.assertIn("SIGABRT 崩溃 1 条", summarize([crash]))
        partial = summarize([crash, "Summary [ 1.0s] 2 tests run: 0 passed, 2 failed, 0 skipped"])
        self.assertIn("共失败 2 条", partial)
        self.assertIn("未分类 1 条", partial)

    def test_separate_logs_even_when_one_is_missing(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "nextest.log").write_text(
                "ABRT [ 0.1s] (1/1) suite test\nSummary [ 1.0s] 1 test run: 0 passed, 1 failed, 0 skipped\n"
            )
            unit, integration = report(root)
            self.assertIn("未知", unit)
            self.assertIn("SIGABRT 崩溃 1 条", integration)

    def test_verify_reports_after_both_test_steps_even_on_failure(self):
        workflow = (Path(__file__).resolve().parents[1] / ".github/workflows/gate-check.yml").read_text()
        verify = workflow.split("\n  verify:\n")[1].split("\n  check-windows:\n")[0]
        step = next(step for step in verify.split("\n      - name: ") if "scripts/verify_failures.py" in step)
        self.assertIn("!cancelled()", step)
        for name in ("workspace_lib", "workspace"):
            self.assertIn(f"steps.{name}.outcome == 'failure'", step)
        self.assertIn('tee -a "$GITHUB_STEP_SUMMARY"', step)
        self.assertLess(verify.index('exit "$integration_status"'), verify.index(step))

"""每晚 Windows / macOS 全量测试的结果收集、判定和 issue 维护。"""

import contextlib
import io
import json
import os
from pathlib import Path
import re
import sys
import tempfile
import unittest
from unittest import mock
import xml.etree.ElementTree as ET

import gate_status
import nightly_report

ROOT = Path(__file__).resolve().parent.parent
WORKFLOWS = ROOT / ".github/workflows"


def junit_text(cases, tests=None):
    root = ET.Element("testsuites", {"tests": str(len(cases) if tests is None else tests)})
    suite = ET.SubElement(root, "testsuite", {"name": "workspace", "tests": str(len(cases))})
    for classname, name, tag in cases:
        case = ET.SubElement(suite, "testcase", {"classname": classname, "name": name})
        if tag:
            ET.SubElement(case, tag, {} if tag == "skipped" else {"message": "boom"})
    return ET.tostring(root, encoding="unicode")


class TempCase(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.tmp = Path(folder.name)


class FailureListTests(TempCase):
    def test_parses_platform_test_and_reason(self):
        entries, errors = nightly_report.parse_failures(
            "# comment\n"
            "\n"
            "windows kiana_core::lib::a 需要 Windows 路径\n"
            "macos kiana_tools::lib::b  只在 macOS 失败，等上游修\n"
        )
        self.assertEqual(errors, [])
        self.assertEqual(entries["windows"], {"kiana_core::lib::a": "需要 Windows 路径"})
        self.assertEqual(entries["macos"], {"kiana_tools::lib::b": "只在 macOS 失败，等上游修"})

    def test_rejects_bad_lines(self):
        entries, errors = nightly_report.parse_failures(
            "windows only_two\n"
            "linux kiana_core::lib::a 平台不对\n"
            "windows kiana_core::lib::a 原因一\n"
            "windows kiana_core::lib::a 原因二\n"
        )
        self.assertEqual(entries["windows"], {"kiana_core::lib::a": "原因一"})
        self.assertEqual(entries["macos"], {})
        self.assertEqual(len(errors), 3)
        self.assertTrue(any("三部分" in error for error in errors))
        self.assertTrue(any("平台" in error for error in errors))
        self.assertTrue(any("重复" in error for error in errors))

    def test_missing_file_is_reported(self):
        entries, errors = nightly_report.read_failures(self.tmp / "missing.txt")
        self.assertEqual(entries, {"windows": {}, "macos": {}})
        self.assertEqual(len(errors), 1)
        self.assertIn("读不到失败名单", errors[0])


class JUnitTests(TempCase):
    def test_counts_pass_skip_fail_error_and_flaky(self):
        path = self.tmp / "junit.xml"
        path.write_text(
            junit_text(
                [
                    ("kiana_core::lib", "passes", ""),
                    ("kiana_core::lib", "skipped", "skipped"),
                    ("kiana_core::lib", "fails", "failure"),
                    ("kiana_core::lib", "errors", "error"),
                    ("kiana_core::lib", "flaky", "flakyFailure"),
                    ("kiana_core::lib", "flaky_error", "flakyError"),
                ]
            ),
            encoding="utf-8",
        )
        report, error = nightly_report.read_junit(path)
        self.assertIsNone(error)
        self.assertEqual(
            report["passed"],
            ["kiana_core::lib::passes", "kiana_core::lib::flaky", "kiana_core::lib::flaky_error"],
        )
        self.assertEqual(report["failed"], ["kiana_core::lib::fails", "kiana_core::lib::errors"])
        self.assertEqual(report["skipped"], ["kiana_core::lib::skipped"])
        self.assertEqual(report["flaky"], ["kiana_core::lib::flaky", "kiana_core::lib::flaky_error"])

    def test_rejects_missing_truncated_and_invalid_reports(self):
        path = self.tmp / "junit.xml"
        report, error = nightly_report.read_junit(path)
        self.assertIsNone(report)
        self.assertIn("没有找到", error)
        path.write_text("<testsuites", encoding="utf-8")
        report, error = nightly_report.read_junit(path)
        self.assertIsNone(report)
        self.assertIn("读不了", error)
        path.write_text(junit_text([("a", "b", "")], tests=2), encoding="utf-8")
        report, error = nightly_report.read_junit(path)
        self.assertIsNone(report)
        self.assertIn("不完整", error)
        path.write_text("<testsuites><testsuite/></testsuites>", encoding="utf-8")
        report, error = nightly_report.read_junit(path)
        self.assertIsNone(report)
        self.assertIn("tests", error)


class SummaryTests(unittest.TestCase):
    def summary(self, report, exit_code=0, allowed=None, failure_errors=None):
        if allowed is None:
            allowed = {"windows": {}, "macos": {}}
        return nightly_report.build_summary("windows", "abc123", exit_code, report, None, allowed, failure_errors or [])

    def test_green_when_no_failures(self):
        summary = self.summary({"passed": ["a", "b", "c"], "failed": [], "skipped": ["d"], "flaky": []})
        self.assertTrue(summary["ok"])
        self.assertEqual(summary["ran"], 3)
        self.assertEqual(summary["skipped"], 1)
        self.assertEqual(summary["passed"], 3)
        self.assertEqual(summary["failed"], 0)
        self.assertEqual(summary["known_failures"], [])
        self.assertEqual(summary["new_failures"], [])
        self.assertEqual(summary["stale_failures"], [])
        self.assertEqual(summary["error"], "")

    def test_new_failure_makes_red(self):
        summary = self.summary({"passed": ["a", "b"], "failed": ["a::new"], "skipped": [], "flaky": []})
        self.assertFalse(summary["ok"])
        self.assertEqual(summary["ran"], 3)
        self.assertEqual(summary["failed"], 1)
        self.assertEqual(summary["new_failures"], ["a::new"])
        self.assertIn("名单外失败", summary["error"])

    def test_known_failure_can_be_green(self):
        summary = self.summary(
            {"passed": [], "failed": ["a::known"], "skipped": [], "flaky": []},
            exit_code=1,
            allowed={"windows": {"a::known": "已知原因"}, "macos": {}},
        )
        self.assertTrue(summary["ok"])
        self.assertEqual(summary["known_failures"], ["a::known"])
        self.assertEqual(summary["new_failures"], [])
        self.assertEqual(summary["stale_failures"], [])
        self.assertEqual(summary["error"], "")

    def test_stale_entries_make_red_for_fixed_and_skipped_tests(self):
        summary = self.summary(
            {"passed": ["a::fixed"], "failed": [], "skipped": ["a::skipped"], "flaky": []},
            allowed={"windows": {"a::fixed": "修好了", "a::skipped": "被跳过"}, "macos": {}},
        )
        self.assertFalse(summary["ok"])
        self.assertEqual(summary["stale_failures"], ["a::fixed", "a::skipped"])
        self.assertIn("名单过期", summary["error"])

    def test_other_platform_entries_do_not_become_stale(self):
        summary = self.summary(
            {"passed": ["a"], "failed": [], "skipped": [], "flaky": []},
            allowed={"windows": {}, "macos": {"m::test": "只属于 macOS"}},
        )
        self.assertTrue(summary["ok"])
        self.assertEqual(summary["stale_failures"], [])

    def test_nonzero_exit_without_failed_case_is_red(self):
        summary = self.summary(
            {"passed": ["a"], "failed": [], "skipped": [], "flaky": []},
            exit_code=1,
        )
        self.assertFalse(summary["ok"])
        self.assertIn("退出码 1", summary["error"])

    def test_missing_or_invalid_report_is_red(self):
        summary = nightly_report.build_summary(
            "windows", "abc123", 2, None, "没有找到测试报告 x", {"windows": {}, "macos": {}}, []
        )
        self.assertFalse(summary["ok"])
        self.assertEqual(summary["ran"], 0)
        self.assertIn("没有找到测试报告", summary["error"])
        self.assertIn("退出码 2", summary["error"])

    def test_zero_ran_is_red(self):
        summary = self.summary({"passed": [], "failed": [], "skipped": ["a"], "flaky": []})
        self.assertFalse(summary["ok"])
        self.assertEqual(summary["ran"], 0)
        self.assertEqual(summary["skipped"], 1)
        self.assertIn("没有跑到任何测试", summary["error"])

    def test_bad_failure_list_is_red(self):
        summary = self.summary(
            {"passed": ["a"], "failed": [], "skipped": [], "flaky": []},
            failure_errors=["失败名单坏了"],
        )
        self.assertFalse(summary["ok"])
        self.assertIn("失败名单坏了", summary["error"])


class CollectTests(TempCase):
    def run_collect(self, source_xml=None, exit_code=0, allowed_text="# empty\n", old_junit=None, platform="windows"):
        junit = self.tmp / "junit.xml"
        if old_junit is not None:
            junit.write_text(old_junit, encoding="utf-8")
        source = self.tmp / "source-junit.xml"
        if source_xml is not None:
            source.write_text(source_xml, encoding="utf-8")
        failures = self.tmp / "failures.txt"
        failures.write_text(allowed_text, encoding="utf-8")
        summary_path = self.tmp / "nightly-summary.json"
        step = self.tmp / "step-summary.md"
        output = self.tmp / "github-output.txt"
        marker = self.tmp / "no-color.txt"
        child = self.tmp / "child.py"
        child.write_text(
            "import os, pathlib, sys\n"
            "junit, marker, source, code = sys.argv[1:5]\n"
            "pathlib.Path(marker).write_text(os.environ.get('NO_COLOR', 'unset'), encoding='utf-8')\n"
            "source = pathlib.Path(source)\n"
            "if source.exists():\n"
            "    pathlib.Path(junit).write_text(source.read_text(encoding='utf-8'), encoding='utf-8')\n"
            "sys.exit(int(code))\n",
            encoding="utf-8",
        )
        env = {
            "GITHUB_STEP_SUMMARY": str(step),
            "GITHUB_OUTPUT": str(output),
            "NO_COLOR": "1",
        }
        with (
            mock.patch.dict(os.environ, env, clear=False),
            mock.patch.object(nightly_report, "git_head", return_value="abc123def4567890"),
        ):
            code = nightly_report.main(
                [
                    "collect",
                    "--platform",
                    platform,
                    "--failures",
                    str(failures),
                    "--summary",
                    str(summary_path),
                    "--junit",
                    str(junit),
                    "--",
                    sys.executable,
                    str(child),
                    str(junit),
                    str(marker),
                    str(source),
                    str(exit_code),
                ]
            )
        summary = json.loads(summary_path.read_text(encoding="utf-8"))
        step_text = step.read_text(encoding="utf-8") if step.exists() else ""
        output_text = output.read_text(encoding="utf-8") if output.exists() else ""
        marker_text = marker.read_text(encoding="utf-8") if marker.exists() else ""
        return code, summary, step_text, output_text, marker_text

    def test_collect_writes_summary_and_step_summary(self):
        code, summary, step, output, marker = self.run_collect(
            source_xml=junit_text(
                [
                    ("kiana_core::lib", "passes", ""),
                    ("kiana_core::lib", "skips", "skipped"),
                    ("kiana_core::lib", "fails", "failure"),
                ]
            ),
            exit_code=1,
        )
        self.assertEqual(code, 0)
        self.assertFalse(summary["ok"])
        self.assertEqual(summary["platform"], "windows")
        self.assertEqual(summary["sha"], "abc123def4567890")
        self.assertEqual(summary["ran"], 2)
        self.assertEqual(summary["skipped"], 1)
        self.assertEqual(summary["passed"], 1)
        self.assertEqual(summary["failed"], 1)
        self.assertEqual(summary["new_failures"], ["kiana_core::lib::fails"])
        self.assertEqual(summary["known_failures"], [])
        self.assertEqual(summary["stale_failures"], [])
        for key in (
            "platform",
            "sha",
            "ok",
            "ran",
            "skipped",
            "passed",
            "failed",
            "known_failures",
            "new_failures",
            "stale_failures",
            "error",
        ):
            self.assertIn(key, summary)
        self.assertIn("跑了 2 条，跳过 1 条", step)
        self.assertIn("名单外失败", step)
        self.assertIn("失败", step)
        self.assertEqual(output, "artifact=yes\n")
        self.assertEqual(marker, "unset")

    def test_collect_known_failure_is_green_and_check_passes(self):
        code, summary, step, _, _ = self.run_collect(
            source_xml=junit_text([("kiana_core::lib", "known", "failure")]),
            exit_code=1,
            allowed_text="windows kiana_core::lib::known 已知原因\n",
        )
        self.assertEqual(code, 0)
        self.assertTrue(summary["ok"])
        self.assertEqual(summary["known_failures"], ["kiana_core::lib::known"])
        self.assertEqual(summary["new_failures"], [])
        self.assertEqual(summary["stale_failures"], [])
        self.assertEqual(summary["error"], "")
        self.assertIn("跑了 1 条，跳过 0 条", step)
        summary_path = self.tmp / "nightly-summary.json"
        self.assertEqual(nightly_report.main(["check", "--summary", str(summary_path)]), 0)

    def test_collect_deletes_old_report_and_keeps_going_when_junit_is_missing(self):
        code, summary, step, output, _ = self.run_collect(
            source_xml=None,
            exit_code=2,
            old_junit=junit_text([("kiana_core::lib", "stale", "")]),
        )
        self.assertEqual(code, 0)
        self.assertFalse(summary["ok"])
        self.assertEqual(summary["ran"], 0)
        self.assertIn("没有找到测试报告", summary["error"])
        self.assertIn("退出码 2", summary["error"])
        self.assertIn("跑了 0 条，跳过 0 条", step)
        self.assertEqual(output, "artifact=yes\n")
        summary_path = self.tmp / "nightly-summary.json"
        self.assertEqual(nightly_report.main(["check", "--summary", str(summary_path)]), 1)

    def test_collect_reports_bad_allowlist_and_stale_entries(self):
        code, summary, _, _, _ = self.run_collect(
            source_xml=junit_text([("kiana_core::lib", "passes", "")]),
            allowed_text=(
                "windows kiana_core::lib::gone 已经修好\n"
                "windows kiana_core::lib::dup 原因一\n"
                "windows kiana_core::lib::dup 原因二\n"
            ),
        )
        self.assertEqual(code, 0)
        self.assertFalse(summary["ok"])
        self.assertEqual(summary["stale_failures"], ["kiana_core::lib::dup", "kiana_core::lib::gone"])
        self.assertIn("名单过期", summary["error"])
        self.assertIn("重复", summary["error"])

    def test_collect_handles_unrunnable_command(self):
        failures = self.tmp / "failures.txt"
        failures.write_text("# empty\n", encoding="utf-8")
        summary_path = self.tmp / "nightly-summary.json"
        output = self.tmp / "github-output.txt"
        with (
            mock.patch.dict(os.environ, {"GITHUB_OUTPUT": str(output)}, clear=False),
            mock.patch.object(nightly_report, "git_head", return_value="abc123"),
        ):
            code = nightly_report.collect(
                "macos",
                failures,
                summary_path,
                self.tmp / "junit.xml",
                ["definitely-not-a-command-for-nightly-tests"],
            )
        self.assertEqual(code, 0)
        summary = json.loads(summary_path.read_text(encoding="utf-8"))
        self.assertFalse(summary["ok"])
        self.assertIn("测试命令没能运行", summary["error"])
        self.assertEqual(output.read_text(encoding="utf-8"), "artifact=yes\n")


class ReportCase(TempCase):
    def setUp(self):
        super().setUp()
        self.results_dir = self.tmp / "nightly-results"
        self.results_dir.mkdir()
        self.failures = self.tmp / "nightly_failures.txt"
        self.failures.write_text("# empty\n", encoding="utf-8")
        self.step_summary = self.tmp / "step-summary.md"
        self.calls = []
        self.issues = []
        self.made = 99
        self.api_error = None
        self.rejected = None

    def api(self, path, method="GET", data=None, raw=False):
        self.calls.append((method, path, data))
        if self.api_error:
            raise self.api_error
        if self.rejected == (method, path):
            return None
        if method == "GET" and path.startswith("issues?labels="):
            return list(self.issues)
        if method == "POST" and path == "issues":
            issue = {"number": self.made, "body": data["body"], "title": data["title"]}
            self.issues.append(issue)
            return issue
        if method == "POST" and path == "labels":
            return {}
        if method == "POST" and path.endswith("/comments"):
            return {}
        if method == "PATCH" and path.startswith("issues/"):
            return {}
        return {}

    def write_summary(self, folder, platform, **fields):
        base = {
            "platform": platform,
            "sha": "deadbeefcafe" + "0" * 28,
            "ok": True,
            "ran": 10,
            "skipped": 2,
            "passed": 10,
            "failed": 0,
            "known_failures": [],
            "new_failures": [],
            "stale_failures": [],
            "error": "",
        }
        base.update(fields)
        path = self.results_dir / folder / "nightly-summary.json"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(base, ensure_ascii=False), encoding="utf-8")

    def run_report(
        self,
        results=None,
        run_number="7",
        run_id="12345",
        git_head="fallbacksha",
        planned_sha="deadbeefcafe" + "0" * 28,
    ):
        if results is None:
            results = {
                "windows": {"result": "success", "outputs": {"artifact": "yes"}},
                "macos": {"result": "success", "outputs": {"artifact": "yes"}},
                "snapshots": {"result": "success", "outputs": {}},
            }
        env = {
            "GITHUB_REPOSITORY": "owner/repo",
            "GITHUB_RUN_ID": run_id,
            "GITHUB_RUN_NUMBER": run_number,
            "NIGHTLY_RESULTS": json.dumps(results),
            "NIGHTLY_RESULTS_DIR": str(self.results_dir),
            "GITHUB_STEP_SUMMARY": str(self.step_summary),
            "GITHUB_SHA": "schedule-default-branch-sha",
            "NIGHTLY_PLANNED_SHA": planned_sha,
        }
        with (
            mock.patch.dict(os.environ, env, clear=False),
            mock.patch.object(gate_status, "api", self.api),
            mock.patch.object(gate_status, "slug", return_value="owner/repo"),
            mock.patch.object(nightly_report, "git_head", return_value=git_head),
            mock.patch.object(nightly_report, "FAILURES", self.failures),
        ):
            return nightly_report.main(["report"])

    def writes(self):
        return [call for call in self.calls if call[0] != "GET"]

    def step_text(self):
        return self.step_summary.read_text(encoding="utf-8") if self.step_summary.exists() else ""

    def assert_no_gate_red(self):
        for method, path, data in self.calls:
            self.assertNotIn("gate-red", path)
            self.assertNotIn("gate-red", json.dumps(data, ensure_ascii=False))

    def test_green_both_closes_open_issue(self):
        self.write_summary("nightly-windows", "windows")
        self.write_summary("nightly-macos", "macos")
        self.issues = [{"number": 5, "body": "<!-- nightly-red run=6 -->"}]
        self.assertEqual(self.run_report(run_number="7"), 0)
        step = self.step_text()
        self.assertIn("- Windows：跑了 10 条，跳过 2 条，通过", step)
        self.assertIn("- macOS：跑了 10 条，跳过 2 条，通过", step)
        self.assertIn("| 系统 | 状态 | 跑了 | 跳过 | 通过 | 失败 | 名单内 | 名单外 | 名单过期 | 说明 |", step)
        self.assertIn(
            "| Windows | 通过 | 10 | 2 | 10 | 0 | 0 | 0 | 0 | 摘要提交：deadbeefcafe0000000000000000000000000000 |",
            step,
        )
        self.assertIn(
            "| macOS | 通过 | 10 | 2 | 10 | 0 | 0 | 0 | 0 | 摘要提交：deadbeefcafe0000000000000000000000000000 |", step
        )
        writes = self.writes()
        self.assertEqual(
            [call[:2] for call in writes],
            [
                ("POST", "issues/5/comments"),
                ("PATCH", "issues/5"),
            ],
        )
        self.assertIn("变绿", writes[0][2]["body"])
        self.assertEqual(writes[1][2]["state"], "closed")
        self.assertIn("- 未引用快照：通过", step)
        self.assert_no_gate_red()

    def test_version_evidence_blocks_closure_and_preserves_failure(self):
        planned = "deadbeefcafe" + "0" * 28
        for windows, macos in [
            ("a" * 40, "b" * 40),
            (planned, ""),
            ("", ""),
            (planned, planned[:12] + "1" * 28),
            ("a" * 40, "a" * 40),
        ]:
            with self.subTest(windows=windows, macos=macos):
                self.calls.clear()
                self.write_summary("nightly-windows", "windows", sha=windows)
                self.write_summary("nightly-macos", "macos", sha=macos)
                self.issues = [{"number": 5, "body": "<!-- nightly-red run=6 -->"}]
                self.assertEqual(self.run_report(), 0)
                self.assertEqual(self.writes(), [])
                self.assertIn("摘要", self.step_text())
        self.calls.clear()
        self.write_summary("nightly-windows", "windows", sha="a" * 40, ok=False, new_failures=["real::failure"])
        self.write_summary("nightly-macos", "macos", sha="b" * 40)
        self.assertEqual(self.run_report(), 0)
        self.assertIn("real::failure", self.writes()[0][2]["body"])
        self.assertIn("不一致", self.writes()[0][2]["body"])

    def test_missing_or_invalid_plan_blocks_closure(self):
        self.write_summary("nightly-windows", "windows")
        self.write_summary("nightly-macos", "macos")
        self.issues = [{"number": 5, "body": "<!-- nightly-red run=6 -->"}]
        for planned_sha in ("", "deadbeefcafe", "z" * 40):
            with self.subTest(planned_sha=planned_sha):
                self.calls.clear()
                self.assertEqual(self.run_report(planned_sha=planned_sha), 0)
                self.assertEqual(self.writes(), [])
                self.assertIn("计划提交号缺失或不是完整 SHA", self.step_text())

    def test_snapshots_failure_creates_red_issue(self):
        self.write_summary("nightly-windows", "windows")
        self.write_summary("nightly-macos", "macos")
        results = {
            "windows": {"result": "success", "outputs": {"artifact": "yes"}},
            "macos": {"result": "success", "outputs": {"artifact": "yes"}},
            "snapshots": {"result": "failure", "outputs": {}},
        }
        self.assertEqual(self.run_report(results=results), 0)
        step = self.step_text()
        self.assertIn("- 未引用快照：失败", step)
        self.assertIn("未引用快照检查失败", step)
        created = [call for call in self.writes() if call[:2] == ("POST", "issues")]
        self.assertEqual(len(created), 1)
        body = created[0][2]["body"]
        self.assertIn("未引用快照 失败", body)
        self.assertIn("未引用快照检查失败", body)
        self.assertIn("| 未引用快照 | 失败 |", body)
        for call in self.writes():
            self.assertNotIn("state", call[2] or {})
        self.assert_no_gate_red()

    def test_snapshots_failure_updates_open_issue(self):
        self.write_summary("nightly-windows", "windows")
        self.write_summary("nightly-macos", "macos")
        self.issues = [{"number": 5, "body": "<!-- nightly-red run=6 -->"}]
        results = {
            "windows": {"result": "success", "outputs": {"artifact": "yes"}},
            "macos": {"result": "success", "outputs": {"artifact": "yes"}},
            "snapshots": {"result": "failure", "outputs": {}},
        }
        self.assertEqual(self.run_report(results=results, run_number="7"), 0)
        writes = self.writes()
        self.assertEqual([call[:2] for call in writes], [("PATCH", "issues/5")])
        self.assertIn("未引用快照", writes[0][2]["body"])
        self.assertNotIn("state", writes[0][2])

    def test_snapshots_cancelled_is_unknown_and_does_not_close(self):
        self.write_summary("nightly-windows", "windows")
        self.write_summary("nightly-macos", "macos")
        self.issues = [{"number": 5, "body": "<!-- nightly-red run=6 -->"}]
        results = {
            "windows": {"result": "success", "outputs": {"artifact": "yes"}},
            "macos": {"result": "success", "outputs": {"artifact": "yes"}},
            "snapshots": {"result": "cancelled", "outputs": {}},
        }
        self.assertEqual(self.run_report(results=results, run_number="7"), 0)
        self.assertEqual(self.writes(), [])
        self.assertIn("- 未引用快照：未完成", self.step_text())

    def test_missing_snapshots_job_is_unknown_and_does_not_close(self):
        self.write_summary("nightly-windows", "windows")
        self.write_summary("nightly-macos", "macos")
        self.issues = [{"number": 5, "body": "<!-- nightly-red run=6 -->"}]
        results = {
            "windows": {"result": "success", "outputs": {"artifact": "yes"}},
            "macos": {"result": "success", "outputs": {"artifact": "yes"}},
        }
        self.assertEqual(self.run_report(results=results, run_number="7"), 0)
        self.assertEqual(self.writes(), [])
        self.assertIn("- 未引用快照：未完成", self.step_text())

    def test_green_without_issue_does_nothing(self):
        self.write_summary("nightly-windows", "windows")
        self.write_summary("nightly-macos", "macos")
        self.assertEqual(self.run_report(), 0)
        self.assertEqual(self.writes(), [])
        self.assertIn("跑了 10 条，跳过 2 条", self.step_text())

    def test_new_failure_creates_unique_issue(self):
        self.write_summary(
            "nightly-windows",
            "windows",
            ok=False,
            ran=12,
            skipped=1,
            passed=10,
            failed=2,
            new_failures=["kiana_core::lib::new_fail"],
            error="名单外失败 1 条",
        )
        self.write_summary("nightly-macos", "macos")
        self.failures.write_text("windows kiana_core::lib::known 已知原因\n", encoding="utf-8")
        self.assertEqual(self.run_report(), 0)
        writes = self.writes()
        self.assertEqual(
            [call[:2] for call in writes],
            [
                ("POST", "labels"),
                ("POST", "issues"),
            ],
        )
        label = writes[0][2]
        self.assertEqual(label["name"], "nightly-red")
        created = writes[1][2]
        self.assertEqual(created["title"], nightly_report.TITLE)
        self.assertEqual(created["labels"], ["nightly-red"])
        body = created["body"]
        self.assertIn("`dev` 提交：`deadbeefcafe`", body)
        self.assertIn("https://github.com/owner/repo/actions/runs/12345", body)
        self.assertIn("| Windows | 失败 | 12 | 1 | 10 | 2 | 0 | 1 | 0 |", body)
        self.assertIn("| macOS | 通过 | 10 | 2 | 10 | 0 | 0 | 0 | 0 |", body)
        self.assertIn("kiana_core::lib::new_fail", body)
        self.assertIn("scripts/nightly_failures.txt", body)
        self.assertIn("只许变短", body)
        self.assertIn("<!-- nightly-red run=7 -->", body)
        self.assertNotIn("schedule-default-branch-sha", body)
        self.assert_no_gate_red()
        self.assertIn("跑了 12 条，跳过 1 条，失败", self.step_text())

    def test_existing_issue_is_updated(self):
        self.write_summary("nightly-windows", "windows")
        self.write_summary(
            "nightly-macos",
            "macos",
            ok=False,
            new_failures=["kiana_tools::lib::mac_fail"],
            error="名单外失败 1 条",
        )
        self.issues = [{"number": 5, "body": "<!-- nightly-red run=6 -->"}]
        self.assertEqual(self.run_report(run_number="7"), 0)
        writes = self.writes()
        self.assertEqual([call[:2] for call in writes], [("PATCH", "issues/5")])
        body = writes[0][2]["body"]
        self.assertIn("<!-- nightly-red run=7 -->", body)
        self.assertIn("kiana_tools::lib::mac_fail", body)
        self.assertIn("| macOS | 失败 |", body)
        self.assert_no_gate_red()

    def test_old_run_does_not_overwrite_newer_record(self):
        self.issues = [{"number": 5, "body": "<!-- nightly-red run=9 -->"}]
        self.write_summary("nightly-windows", "windows", ok=False, new_failures=["a::b"], error="名单外失败 1 条")
        self.write_summary("nightly-macos", "macos")
        self.assertEqual(self.run_report(run_number="7"), 0)
        self.assertEqual(self.writes(), [])
        self.calls.clear()
        self.write_summary("nightly-windows", "windows")
        self.assertEqual(self.run_report(run_number="7"), 0)
        self.assertEqual(self.writes(), [])

    def test_cancelled_job_does_not_close_or_create(self):
        self.write_summary("nightly-macos", "macos")
        self.issues = [{"number": 5, "body": "<!-- nightly-red run=6 -->"}]
        results = {
            "windows": {"result": "cancelled", "outputs": {}},
            "macos": {"result": "success", "outputs": {"artifact": "yes"}},
        }
        self.assertEqual(self.run_report(results=results, run_number="7"), 0)
        self.assertEqual(self.writes(), [])
        self.assertIn("- Windows：没有摘要，未完成", self.step_text())
        self.calls.clear()
        self.issues = []
        self.assertEqual(self.run_report(results=results, run_number="8"), 0)
        self.assertEqual(self.writes(), [])

    def test_cancelled_with_other_red_updates_issue(self):
        self.write_summary("nightly-macos", "macos", ok=False, new_failures=["a::mac"], error="名单外失败 1 条")
        results = {
            "windows": {"result": "cancelled", "outputs": {}},
            "macos": {"result": "failure", "outputs": {"artifact": "yes"}},
        }
        self.assertEqual(self.run_report(results=results), 0)
        created = [call for call in self.writes() if call[:2] == ("POST", "issues")]
        self.assertEqual(len(created), 1)
        body = created[0][2]["body"]
        self.assertIn("Windows 未完成", body)
        self.assertIn("macOS 失败", body)
        self.assertIn("任务 cancelled，不算绿", body)
        self.assertIn("没跑完", body)
        self.assertIn("a::mac", body)

    def test_missing_summary_is_red_and_uses_planned_sha(self):
        self.write_summary("nightly-macos", "macos", sha="")
        self.assertEqual(self.run_report(git_head="fallback123456"), 0)
        created = [call for call in self.writes() if call[:2] == ("POST", "issues")]
        self.assertEqual(len(created), 1)
        body = created[0][2]["body"]
        self.assertIn("`dev` 提交：`deadbeefcafe`", body)
        self.assertIn("任务成功但没有摘要", body)
        self.assertIn("| Windows | 失败 | — | — | — | — | — | — | — |", body)
        self.assertNotIn("schedule-default-branch-sha", body)
        self.assertIn("- Windows：没有摘要，失败", self.step_text())

    def test_failed_job_without_summary_is_red(self):
        self.write_summary("nightly-macos", "macos")
        results = {
            "windows": {"result": "failure", "outputs": {}},
            "macos": {"result": "success", "outputs": {"artifact": "yes"}},
        }
        self.assertEqual(self.run_report(results=results), 0)
        created = [call for call in self.writes() if call[:2] == ("POST", "issues")]
        self.assertEqual(len(created), 1)
        self.assertIn("任务 failure，没有摘要", created[0][2]["body"])

    def test_summary_is_grouped_by_platform_not_folder_name(self):
        self.write_summary("nightly-macos", "windows", ok=False, new_failures=["a::win"], error="名单外失败 1 条")
        self.write_summary("nightly-windows", "macos")
        self.assertEqual(self.run_report(), 0)
        created = [call for call in self.writes() if call[:2] == ("POST", "issues")]
        self.assertEqual(len(created), 1)
        body = created[0][2]["body"]
        self.assertIn("- Windows `a::win`", body)
        self.assertIn("| macOS | 通过 | 10 | 2 | 10 | 0 | 0 | 0 | 0 |", body)

    def test_stale_allowlist_and_known_failure_reasons_are_listed(self):
        self.write_summary(
            "nightly-windows",
            "windows",
            ok=False,
            known_failures=["kiana_core::lib::known"],
            stale_failures=["kiana_core::lib::fixed"],
            error="名单过期 1 条",
        )
        self.write_summary("nightly-macos", "macos")
        self.failures.write_text(
            "windows kiana_core::lib::known 已知原因\nwindows kiana_core::lib::fixed 旧原因\n",
            encoding="utf-8",
        )
        self.issues = [{"number": 5, "body": "<!-- nightly-red run=6 -->"}]
        self.assertEqual(self.run_report(run_number="7"), 0)
        body = self.writes()[0][2]["body"]
        self.assertIn("过期名单", body)
        self.assertIn("kiana_core::lib::fixed", body)
        self.assertIn("旧原因", body)
        self.assertIn("删掉对应行", body)
        self.assertIn("名单内失败", body)
        self.assertIn("kiana_core::lib::known", body)
        self.assertIn("已知原因", body)

    def test_invalid_summary_file_is_red(self):
        bad = self.results_dir / "nightly-windows" / "nightly-summary.json"
        bad.parent.mkdir(parents=True, exist_ok=True)
        bad.write_text("{broken", encoding="utf-8")
        self.write_summary("nightly-macos", "macos")
        self.assertEqual(self.run_report(), 0)
        created = [call for call in self.writes() if call[:2] == ("POST", "issues")]
        self.assertEqual(len(created), 1)
        body = created[0][2]["body"]
        self.assertIn("读不了", body)
        self.assertIn("任务成功但没有摘要", body)
        self.assertIn("摘要：", self.step_text())

    def test_bad_failure_list_keeps_green_issue_open(self):
        self.write_summary("nightly-windows", "windows")
        self.write_summary("nightly-macos", "macos")
        self.failures.write_text("windows missing_reason\n", encoding="utf-8")
        self.issues = [{"number": 5, "body": "<!-- nightly-red run=6 -->"}]
        self.assertEqual(self.run_report(run_number="7"), 0)
        writes = self.writes()
        self.assertEqual([call[:2] for call in writes], [("PATCH", "issues/5")])
        self.assertNotIn("state", writes[0][2])
        self.assertIn("失败名单", writes[0][2]["body"])
        self.assertIn("三部分", writes[0][2]["body"])
        self.assertIn("失败名单：", self.step_text())

    def test_long_failure_lists_keep_counts_and_the_run_marker_on_create_and_update(self):
        self.write_summary("nightly-macos", "macos")
        for count in (700, 5000):
            names = [f"kiana-core::suite::case_{i:04d}_{'长' * 100}" for i in range(count)]
            self.write_summary(
                "nightly-windows", "windows", ok=False, ran=count, passed=0, failed=count, new_failures=names
            )
            self.assertEqual(self.run_report(run_number=str(count)), 0)
            method, path, data = self.writes()[-1]
            self.assertEqual((method, path), ("POST", "issues") if count == 700 else ("PATCH", "issues/99"))
            body = data["body"]
            self.assertLessEqual(len(body.encode()), 65536)
            self.assertIn(f"| Windows | 失败 | {count} | 2 | 0 | {count} | 0 | {count} |", body)
            self.assertIn(f"`kiana-core::suite` {count} 条", body)
            shown = sum(name in body for name in names)
            self.assertGreater(shown, 0)
            self.assertLessEqual(shown, 50)
            self.assertIn(f"省略 {count - shown} 条", body)
            self.assertIn("nightly-windows", body)
            self.assertEqual(nightly_report.seen_run(data), count)

    def test_limits_also_cover_errors_known_and_stale_failures_on_both_platforms(self):
        names = [f"suite::case_{i:04d}_{'甲' * 100}" for i in range(700)]
        for platform in nightly_report.PLATFORMS:
            self.write_summary(
                platform, platform, ok=False, error="错" * 70000, known_failures=names, stale_failures=names
            )
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(self.run_report(), 0)
        body = self.issues[0]["body"]
        self.assertLessEqual(len(body.encode()), 65536)
        self.assertIn("nightly-windows", body)
        self.assertIn("nightly-macos", body)
        self.assertIn("名单内失败", body)
        self.assertIn("过期名单", body)
        self.assertEqual(nightly_report.seen_run(self.issues[0]), 7)

    def test_unconfirmed_github_read_create_and_update_fail_the_report(self):
        self.write_summary("windows", "windows", ok=False, new_failures=["suite::test"])
        self.write_summary("macos", "macos")
        for request in (
            ("GET", "issues?labels=nightly-red&state=open&per_page=5"),
            ("POST", "issues"),
            ("PATCH", "issues/2"),
        ):
            self.calls.clear()
            self.rejected = request
            if request[0] == "PATCH":
                self.issues = [{"number": 2, "body": "<!-- nightly-red run=1 -->"}]
            buffer = io.StringIO()
            with self.subTest(request=request), contextlib.redirect_stdout(buffer):
                self.assertNotEqual(self.run_report(), 0)
                self.assertIn("::error::", buffer.getvalue())
                self.assertIn(" ".join(request), buffer.getvalue())
                self.assertEqual(self.calls[-1][:2], request)
                if request[0] == "GET":
                    self.assertEqual(self.writes(), [])

    def test_report_exception_fails_the_job(self):
        self.write_summary("nightly-windows", "windows", ok=False, new_failures=["a::b"], error="名单外失败 1 条")
        self.write_summary("nightly-macos", "macos")
        self.api_error = RuntimeError("boom")
        buffer = io.StringIO()
        with contextlib.redirect_stdout(buffer):
            code = self.run_report()
        self.assertNotEqual(code, 0)
        self.assertIn("::error::", buffer.getvalue())
        self.assertIn("boom", buffer.getvalue())

    def test_rejected_issue_shows_github_validation_reason_without_the_submitted_body(self):
        payload = {
            "message": "Validation Failed",
            "errors": [{"field": "body", "message": "body is too long", "value": "submitted text"}],
        }
        reply = mock.Mock(returncode=1, stderr="gh: Validation Failed (HTTP 422)", stdout=json.dumps(payload))
        capture = io.StringIO()
        with (
            mock.patch.object(gate_status, "slug", return_value="owner/repo"),
            mock.patch.dict(os.environ, GITHUB_ACTIONS="true"),
            mock.patch("shutil.which", return_value="gh"),
            mock.patch("subprocess.run", return_value=reply) as post,
            contextlib.redirect_stderr(capture),
        ):
            self.assertIsNone(gate_status.api("issues", "POST", {"body": "submitted text"}))
        post.assert_called_once()
        self.assertIn("HTTP 422", capture.getvalue())
        self.assertIn("body is too long", capture.getvalue())
        self.assertNotIn("submitted text", capture.getvalue())

    def test_http_rejection_without_gh_shows_reason_and_returns_failure(self):
        payload = io.BytesIO(b'{"message":"write was rejected"}')
        error = gate_status.urllib.error.HTTPError("url", 403, "Forbidden", {}, payload)
        capture = io.StringIO()
        with (
            mock.patch.object(gate_status, "slug", return_value="owner/repo"),
            mock.patch.dict(os.environ, GITHUB_ACTIONS="true"),
            mock.patch("shutil.which", return_value=None),
            mock.patch("urllib.request.urlopen", side_effect=error),
            contextlib.redirect_stderr(capture),
        ):
            self.assertIsNone(gate_status.api("issues/9", "PATCH", {"body": "example"}))
        self.assertIn("HTTP 403", capture.getvalue())
        self.assertIn("write was rejected", capture.getvalue())


class WorkflowTests(unittest.TestCase):
    def job(self, text, name):
        match = re.search(rf"(?m)^  {re.escape(name)}:\n((?:(?:    .*|  #.*)?\n)*)", text)
        self.assertIsNotNone(match, name)
        return match.group(0)

    def test_windows_and_macos_run_same_clippy_as_linux(self):
        text = (WORKFLOWS / "gate-check.yml").read_text(encoding="utf-8")
        command = "cargo clippy --locked --workspace --lib --bins --no-deps -- -D warnings"
        for job, key, tests in (("check-windows", "kiana-windows", "test-windows"),
                                ("verify-seatbelt-macos", "kiana-macos", "verify-seatbelt-macos")):
            body = self.job(text, job)
            self.assertIn('toolchain: "1.99.1"', body)
            self.assertIn("components: clippy", body)
            self.assertIn(f"shared-key: {key}", body)
            self.assertIn(f"run: {command}", body)
            self.assertIn("cargo nextest run", self.job(text, tests))

    def test_nightly_workflow_contract(self):
        text = (WORKFLOWS / "nightly.yml").read_text(encoding="utf-8")
        self.assertIn("name: Nightly Windows and macOS tests", text)
        self.assertIn("\n  schedule:\n", text)
        self.assertIn('- cron: "23 18 * * *"', text)
        self.assertIn("\n  workflow_dispatch:\n", text)
        self.assertNotIn("pull_request:", text)
        self.assertNotIn("\n  push:", text)
        self.assertNotIn("continue-on-error", text)
        self.assertNotIn("|| true", text)
        self.assertNotIn("|| exit 0", text)
        self.assertNotIn("gate-red", text)
        self.assertIn("  group: nightly-windows-macos\n", text)
        self.assertIn("  cancel-in-progress: false\n", text)
        for key in (
            'RUSTUP_TOOLCHAIN: "1.99.1"',
            'CARGO_INCREMENTAL: "0"',
            'CARGO_PROFILE_DEV_DEBUG: "0"',
            "CARGO_PROFILE_DEV_STRIP: debuginfo",
        ):
            self.assertIn(key, text)
        for action in re.findall(r"uses:\s*([^\s#]+)", text):
            self.assertRegex(action, r"@[0-9a-f]{40}$", action)
        windows = self.job(text, "windows")
        self.assertIn("runs-on: windows-latest", windows)
        self.assertIn("timeout-minutes: 180", windows)
        self.assertIn("ref: ${{ needs.resolve.outputs.sha }}", windows)
        self.assertIn("persist-credentials: false", windows)
        self.assertIn('python-version: "3.12"', windows)
        self.assertIn("choco install fd ripgrep --yes --no-progress", windows)
        self.assertIn("cargo build --locked -p kiana-env", windows)
        self.assertIn("cargo build --locked -p kiana-codemode --example worker_process_exit", windows)
        self.assertIn("target/debug/kiana-env.exe", windows)
        self.assertIn("id: collect", windows)
        self.assertIn(
            "python -B scripts/nightly_report.py collect --platform windows "
            "--failures scripts/nightly_failures.txt --summary nightly-summary.json -- "
            "cargo nextest run --locked --workspace --profile ci --test-threads 4",
            windows,
        )
        self.assertIn("python -B scripts/nightly_report.py check --summary nightly-summary.json", windows)
        self.assertIn("artifact: ${{ steps.collect.outputs.artifact }}", windows)
        self.assertIn("if: ${{ !cancelled() }}", windows)
        self.assertIn("if-no-files-found: warn", windows)
        self.assertIn("name: nightly-windows", windows)
        self.assertIn("actions/upload-artifact@cf430e030ddbb5b0abf93d22962f4752f3646cd9", windows)
        macos = self.job(text, "macos")
        self.assertIn("runs-on: macos-15", macos)
        self.assertIn("timeout-minutes: 180", macos)
        self.assertIn("ref: ${{ needs.resolve.outputs.sha }}", macos)
        self.assertIn("brew install fd ripgrep", macos)
        self.assertIn("set -euo pipefail", macos)
        self.assertIn("target/debug/kiana-env", macos)
        self.assertIn(
            "python3 -B scripts/nightly_report.py collect --platform macos "
            "--failures scripts/nightly_failures.txt --summary nightly-summary.json -- "
            "cargo nextest run --locked --workspace --profile ci --test-threads 4",
            macos,
        )
        self.assertIn("python3 -B scripts/nightly_report.py check --summary nightly-summary.json", macos)
        self.assertIn("name: nightly-macos", macos)
        self.assertIn("actions/upload-artifact@cf430e030ddbb5b0abf93d22962f4752f3646cd9", macos)
        snapshots = self.job(text, "snapshots")
        self.assertIn("runs-on: ubuntu-24.04", snapshots)
        self.assertIn("timeout-minutes: 120", snapshots)
        self.assertIn("ref: ${{ needs.resolve.outputs.sha }}", snapshots)
        self.assertIn("persist-credentials: false", snapshots)
        self.assertIn('python-version: "3.12"', snapshots)
        self.assertIn('toolchain: "1.99.1"', snapshots)
        self.assertNotIn("rust-cache", text, "夜里的缓存会把白天每个 PR 要用的挤掉")
        self.assertIn("cargo build --locked -p kiana-env", snapshots)
        self.assertIn("cargo build --locked -p kiana-codemode --example worker_process_exit", snapshots)
        self.assertIn("KIANA_ENV_DAEMON", snapshots)
        self.assertIn("cargo install cargo-insta --version 1.49.0 --locked", snapshots)
        self.assertIn(
            "        env:\n"
            "          NEXTEST_PROFILE: ci\n"
            '          NEXTEST_TEST_THREADS: "4"\n'
            "        run: cargo insta test --workspace --unreferenced=reject --check --test-runner nextest",
            snapshots,
        )
        report = self.job(text, "report")
        self.assertIn("grep -Fx 'NIGHTLY_VERSION_EVIDENCE = 1' scripts/nightly_report.py", report)
        self.assertIn("needs: [resolve, windows, macos, snapshots]", report)
        self.assertIn("if: ${{ always() && needs.resolve.result == 'success' }}", report)
        self.assertNotIn("!cancelled()", report)
        self.assertIn("runs-on: ubuntu-24.04", report)
        self.assertIn("timeout-minutes: 10", report)
        self.assertIn("actions: read", report)
        self.assertIn("contents: read", report)
        self.assertIn("issues: write", report)
        self.assertIn("ref: ${{ needs.resolve.outputs.sha }}", report)
        self.assertIn("persist-credentials: false", report)
        self.assertIn("actions/download-artifact@9000827ccba6bdab643e8b6fd33ac0654aef8333", report)
        self.assertIn("pattern: nightly-*", report)
        self.assertIn("path: nightly-results", report)
        self.assertIn("merge-multiple: false", report)
        self.assertIn("needs.windows.outputs.artifact == 'yes'", report)
        self.assertIn("needs.macos.outputs.artifact == 'yes'", report)
        self.assertIn("GH_TOKEN: ${{ github.token }}", report)
        self.assertIn("NIGHTLY_RESULTS: ${{ toJSON(needs) }}", report)
        self.assertIn("NIGHTLY_RESULTS_DIR: nightly-results", report)
        self.assertIn("python3 -B scripts/nightly_report.py report", report)
        self.assertEqual(text.count("issues: write"), 1)

    def test_nightly_failures_starts_empty(self):
        text = (ROOT / "scripts/nightly_failures.txt").read_text(encoding="utf-8")
        self.assertIn("只许变短", text)
        entries, errors = nightly_report.parse_failures(text)
        self.assertEqual(errors, [])
        self.assertEqual(entries, {"windows": {}, "macos": {}})

    def test_wiki_links_to_nightly_files(self):
        wiki = (ROOT / "docs/wiki/10-engineering-operations.md").read_text(encoding="utf-8")
        for link in ("../../.github/workflows/nightly.yml", "../../scripts/nightly_failures.txt"):
            self.assertIn(link, wiki)
            self.assertTrue((ROOT / "docs/wiki" / link).resolve().exists(), link)


if __name__ == "__main__":
    unittest.main()

"""每晚性能基准：日志解析、30 天趋势、连续两晚回退和 workflow 契约。"""

import datetime
import json
import re
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import gate_status
import perf_report

ROOT = Path(__file__).resolve().parent.parent
WORKFLOWS = ROOT / ".github/workflows"


def startup_text(help_cold=12.345, first_frame=45.678):
    return (
        "--help warm: median 4.000 ms, target < 15.0 ms, samples [4.0]\n"
        f"--help cold: median {help_cold:.3f} ms, target < 15.0 ms, samples [12.0]\n"
        f"TUI first frame: median {first_frame:.3f} ms, target < 100.0 ms, samples [45.0]\n"
    )


def transcript_text(value=1.234):
    return f"steady: {value:.3f} ms/frame (200 frames)\n"


def streaming_text(value=2.345):
    return (
        "steady: 0.900 ms/frame (20 frames)\n"
        "scroll: 1.000 ms/frame (20 frames)\n"
        f"streaming: {value:.3f} ms/frame (10 frames)\n"
        "resize: 1.100 ms/frame (10 frames)\n"
    )


def rec(day, **values):
    record = {
        "date": day,
        "help_cold_ms": 10.0,
        "first_frame_ms": 100.0,
        "transcript_frame_ms": 1.0,
        "streaming_frame_ms": 2.0,
    }
    record.update(values)
    return record


def daily(values, metric="help_cold_ms"):
    start = datetime.date(2026, 12, 1)
    history = []
    for index, value in enumerate(values):
        record = rec((start + datetime.timedelta(days=index)).isoformat())
        record[metric] = value
        history.append(record)
    return history


class TempCase(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.tmp = Path(folder.name)


class ParseTests(unittest.TestCase):
    def test_startup_log_ignores_warm_and_reads_cold_and_first_frame(self):
        self.assertEqual(
            perf_report.parse_startup_log(startup_text()),
            {"help_cold_ms": 12.345, "first_frame_ms": 45.678},
        )

    def test_startup_log_without_cold_raises(self):
        text = (
            "--help warm: median 4.000 ms, target < 15.0 ms, samples [4.0]\n"
            "TUI first frame: median 45.678 ms, target < 100.0 ms, samples [45.0]\n"
        )
        with self.assertRaises(perf_report.PerfError):
            perf_report.parse_startup_log(text)

    def test_transcript_and_streaming_logs(self):
        self.assertEqual(perf_report.parse_transcript_log(transcript_text(1.234)), 1.234)
        self.assertEqual(perf_report.parse_streaming_log(streaming_text(3.456)), 3.456)

    def test_missing_line_raises(self):
        with self.assertRaises(perf_report.PerfError):
            perf_report.parse_transcript_log("scroll: 2.000 ms/frame (200 frames)\n")
        with self.assertRaises(perf_report.PerfError):
            perf_report.parse_streaming_log("steady: 1.234 ms/frame (200 frames)\n")

    def test_takes_the_last_match(self):
        text = "steady: 1.000 ms/frame (1 frames)\nsteady: 2.000 ms/frame (2 frames)\n"
        self.assertEqual(perf_report.parse_transcript_log(text), 2.0)


class CollectTests(TempCase):
    def write(self, name, text):
        path = self.tmp / name
        path.write_text(text, encoding="utf-8")
        return path

    def test_medians_three_runs(self):
        startups = [
            self.write(f"s{i}.log", startup_text(help_cold=value, first_frame=100.0 + value))
            for i, value in enumerate((10.0, 20.0, 30.0))
        ]
        transcripts = [self.write(f"t{i}.log", transcript_text(value)) for i, value in enumerate((1.0, 2.0, 3.0))]
        streamings = [self.write(f"x{i}.log", streaming_text(value)) for i, value in enumerate((4.0, 5.0, 6.0))]
        output = self.tmp / "perf.json"
        payload = perf_report.collect(
            startups,
            transcripts,
            streamings,
            output,
            date="2026-12-27",
            runner="runner-1",
            run_url="https://example.test/run/1",
        )
        self.assertEqual(payload["date"], "2026-12-27")
        self.assertEqual(payload["runner"], "runner-1")
        self.assertEqual(payload["samples"]["help_cold_ms"], [10.0, 20.0, 30.0])
        self.assertEqual(
            payload["metrics"],
            {
                "help_cold_ms": 20.0,
                "first_frame_ms": 120.0,
                "transcript_frame_ms": 2.0,
                "streaming_frame_ms": 5.0,
            },
        )
        self.assertEqual(json.loads(output.read_text(encoding="utf-8")), payload)

    def test_collect_needs_every_log_kind(self):
        output = self.tmp / "perf.json"
        with self.assertRaises(perf_report.PerfError):
            perf_report.collect([], [], [], output, date="2026-12-27")

    def test_main_returns_1_when_metric_missing(self):
        startup = self.write(
            "s.log",
            "--help cold: median 10.000 ms, target < 15.0 ms, samples [10.0]\n",
        )
        transcript = self.write("t.log", transcript_text())
        streaming = self.write("x.log", streaming_text())
        output = self.tmp / "perf.json"
        code = perf_report.main(
            [
                "collect",
                "--startup-log",
                str(startup),
                "--transcript-log",
                str(transcript),
                "--streaming-log",
                str(streaming),
                "--output",
                str(output),
                "--date",
                "2026-12-27",
            ]
        )
        self.assertEqual(code, 1)
        self.assertFalse(output.exists())

    def test_collect_accepts_three_files_per_option_and_repeated_options(self):
        groups = []
        for kind, make in (("startup", startup_text), ("transcript", transcript_text), ("streaming", streaming_text)):
            paths = [str(self.write(f"{kind}-{i}.log", make(value))) for i, value in enumerate((3.0, 1.0, 2.0))]
            groups.append((f"--{kind}-log", paths))
        output = self.tmp / "perf.json"
        for repeat in (False, True):
            with self.subTest(repeat=repeat):
                args = ["collect", "--output", str(output)]
                for flag, paths in groups:
                    if repeat:
                        args.extend([flag, paths[0], flag, *paths[1:]])
                    else:
                        args.extend([flag, *paths])
                self.assertEqual(perf_report.main(args), 0)
                payload = json.loads(output.read_text(encoding="utf-8"))
                for metric in perf_report.METRICS:
                    self.assertEqual(len(payload["samples"][metric]), 3)
                for metric in ("help_cold_ms", "transcript_frame_ms", "streaming_frame_ms"):
                    self.assertEqual(payload["samples"][metric], [3.0, 1.0, 2.0])
                    self.assertEqual(payload["metrics"][metric], 2.0)
                output.unlink()

    def test_main_writes_the_payload(self):
        startup = self.write("s.log", startup_text())
        transcript = self.write("t.log", transcript_text())
        streaming = self.write("x.log", streaming_text())
        output = self.tmp / "perf.json"
        code = perf_report.main(
            [
                "collect",
                "--startup-log",
                str(startup),
                "--transcript-log",
                str(transcript),
                "--streaming-log",
                str(streaming),
                "--output",
                str(output),
                "--date",
                "2026-12-27",
            ]
        )
        self.assertEqual(code, 0)
        payload = json.loads(output.read_text(encoding="utf-8"))
        self.assertEqual(payload["metrics"]["help_cold_ms"], 12.345)
        self.assertEqual(payload["metrics"]["streaming_frame_ms"], 2.345)


class LoadRecordTests(TempCase):
    def write(self, payload):
        path = self.tmp / "perf.json"
        path.write_text(json.dumps(payload), encoding="utf-8")
        return path

    def test_loads_four_metrics(self):
        path = self.write({"date": "2026-12-27", "metrics": {m: 1.5 for m in perf_report.METRICS}})
        self.assertEqual(perf_report.load_record(path)["date"], "2026-12-27")

    def test_rejects_missing_or_non_numeric_metric(self):
        for metrics in (
            {"help_cold_ms": 1.0, "first_frame_ms": 1.0, "transcript_frame_ms": 1.0},
            {"help_cold_ms": True, "first_frame_ms": 1.0, "transcript_frame_ms": 1.0, "streaming_frame_ms": 1.0},
        ):
            with self.assertRaises(perf_report.PerfError):
                perf_report.load_record(self.write({"date": "2026-12-27", "metrics": metrics}))

    def test_rejects_bad_date(self):
        path = self.write({"date": "12/27/2026", "metrics": {m: 1.5 for m in perf_report.METRICS}})
        with self.assertRaises(perf_report.PerfError):
            perf_report.load_record(path)


class HistoryTests(unittest.TestCase):
    def test_render_and_parse_roundtrip(self):
        history = [rec("2026-12-25"), rec("2026-12-26", help_cold_ms=12.5)]
        body = perf_report.render_trend_body(history)
        self.assertEqual(perf_report.parse_history(body), history)
        self.assertIn(perf_report.TABLE_HEADER, body)
        rows = [line for line in body.splitlines() if line.startswith("| 20")]
        self.assertEqual(len(rows), 2)
        self.assertIn("| 2026-12-26 | 12.500 | 100.000 | 1.000 | 2.000 |", body)

    def test_empty_body_is_empty_history(self):
        self.assertEqual(perf_report.parse_history(""), [])

    def test_broken_marker_raises(self):
        for body in (
            '<!-- perf-history: [{"date": ] -->',
            "<!-- perf-history: [1, 2] -->",
            '<!-- perf-history: [{"date": "2026-12-27"}] -->',
            "<!-- perf-history: not json -->",
        ):
            with self.assertRaises(perf_report.PerfError):
                perf_report.parse_history(body)

    def test_merge_replaces_same_date(self):
        history = [rec("2026-12-26", help_cold_ms=1.0), rec("2026-12-27", help_cold_ms=2.0)]
        merged = perf_report.merge_history(history, rec("2026-12-27", help_cold_ms=9.0))
        self.assertEqual(len(merged), 2)
        self.assertEqual(merged[-1]["help_cold_ms"], 9.0)

    def test_merge_keeps_only_last_30_days(self):
        start = datetime.date(2026, 11, 1)
        history = [rec((start + datetime.timedelta(days=i)).isoformat()) for i in range(40)]
        merged = perf_report.merge_history(history, history[-1])
        self.assertEqual(len(merged), 30)
        self.assertEqual(merged[0]["date"], "2026-11-11")
        self.assertEqual(merged[-1]["date"], "2026-12-10")

    def test_merge_sorts_by_date(self):
        history = [rec("2026-12-27"), rec("2026-12-25")]
        merged = perf_report.merge_history(history, rec("2026-12-26"))
        self.assertEqual([item["date"] for item in merged], ["2026-12-25", "2026-12-26", "2026-12-27"])


class RegressionTests(unittest.TestCase):
    def test_two_consecutive_nights_trigger(self):
        found = perf_report.detect_regressions(daily([100, 100, 100, 150, 150]))
        self.assertEqual(len(found), 1)
        self.assertEqual(found[0]["metric"], "help_cold_ms")
        self.assertEqual(found[0]["values"], [150.0, 150.0])
        self.assertEqual(found[0]["baseline"], 100.0)
        self.assertEqual(found[0]["baseline_days"], 3)

    def test_single_night_spike_does_not_trigger(self):
        self.assertEqual(perf_report.detect_regressions(daily([100, 100, 100, 100, 150])), [])

    def test_ten_percent_does_not_trigger(self):
        self.assertEqual(perf_report.detect_regressions(daily([100, 100, 100, 110, 110])), [])

    def test_exactly_twenty_percent_does_not_trigger(self):
        self.assertEqual(perf_report.detect_regressions(daily([100, 100, 100, 120, 120])), [])

    def test_needs_three_baseline_days(self):
        self.assertEqual(perf_report.detect_regressions(daily([100, 100, 150, 150])), [])

    def test_gap_breaks_consecutive_nights(self):
        history = daily([100, 100, 100, 150, 150])
        history[-1]["date"] = "2026-12-07"
        self.assertEqual(perf_report.detect_regressions(history), [])

    def test_baseline_is_last_seven_days_only(self):
        found = perf_report.detect_regressions(daily([1000] * 5 + [100] * 7 + [150, 150]))
        self.assertEqual(len(found), 1)
        self.assertEqual(found[0]["baseline"], 100.0)
        self.assertEqual(found[0]["baseline_days"], 7)

    def test_only_changed_metric_is_reported(self):
        history = daily([10, 10, 10, 15, 15])
        found = perf_report.detect_regressions(history)
        self.assertEqual([item["metric"] for item in found], ["help_cold_ms"])


class ReportCase(TempCase):
    def setUp(self):
        super().setUp()
        self.calls = []
        self.issues = []
        self.labels = []
        self.comments = []
        self.next_number = 100
        self.api_error = None

    def api(self, path, method="GET", data=None, raw=False):
        self.calls.append((method, path, data))
        if self.api_error:
            raise self.api_error
        if method == "GET" and path.startswith("issues?labels="):
            label = path.split("labels=")[1].split("&")[0]
            return [
                issue
                for issue in self.issues
                if issue.get("state", "open") == "open" and label in issue.get("labels", [])
            ]
        if method == "POST" and path == "issues":
            issue = {
                "number": self.next_number,
                "title": data.get("title"),
                "body": data.get("body"),
                "labels": list(data.get("labels", [])),
                "state": "open",
            }
            self.next_number += 1
            self.issues.append(issue)
            return issue
        if method == "POST" and path == "labels":
            self.labels.append(data.get("name"))
            return {}
        if method == "POST" and path.endswith("/comments"):
            self.comments.append((path, data["body"]))
            return {}
        if method == "PATCH" and path.startswith("issues/"):
            number = int(path.split("/")[1])
            for issue in self.issues:
                if issue["number"] == number:
                    issue.update(data)
            return {"number": number}
        return {}

    def add_issue(self, number, labels, body=""):
        issue = {"number": number, "title": "t", "body": body, "labels": list(labels), "state": "open"}
        self.issues.append(issue)
        return issue

    def write_input(self, date="2026-12-27", **metrics):
        values = {
            "help_cold_ms": 10.0,
            "first_frame_ms": 100.0,
            "transcript_frame_ms": 1.0,
            "streaming_frame_ms": 2.0,
        }
        values.update(metrics)
        path = self.tmp / f"perf-{date}.json"
        path.write_text(json.dumps({"date": date, "metrics": values}), encoding="utf-8")
        return path

    def run_command(self, *args):
        with (
            mock.patch.object(gate_status, "api", self.api),
            mock.patch.object(gate_status, "slug", return_value="owner/repo"),
        ):
            return perf_report.main(list(args))

    def run_report(self, path):
        return self.run_command("report", "--input", str(path))

    def trend_issues(self):
        return [issue for issue in self.issues if "perf-trend" in issue.get("labels", [])]

    def regression_issues(self):
        return [issue for issue in self.issues if "perf-regression" in issue.get("labels", [])]

    def patched(self, number):
        return [call for call in self.calls if call[0] == "PATCH" and call[1] == f"issues/{number}"]


class ReportTests(ReportCase):
    def test_failed_measurement_opens_trend_without_a_sample(self):
        self.assertEqual(self.run_command("failure", "--run-id", "123"), 0)
        (issue,) = self.trend_issues()
        self.assertIn("https://github.com/owner/repo/actions/runs/123", issue["body"])
        self.assertEqual(perf_report.parse_history(issue["body"]), [])
        self.assertEqual(self.regression_issues(), [])

    def test_failed_measurement_preserves_samples_and_regression_until_recovery(self):
        history = daily([10, 10, 10, 15, 15])
        trend = self.add_issue(1, ["perf-trend"], perf_report.render_trend_body(history))
        regression = self.add_issue(2, ["perf-regression"], "original")
        for run_id in (456, 457):
            self.assertEqual(self.run_command("failure", "--run-id", str(run_id)), 0)
        self.assertEqual(self.trend_issues(), [trend])
        self.assertNotIn("/runs/456", trend["body"])
        self.assertIn("/runs/457", trend["body"])
        self.assertEqual(perf_report.parse_history(trend["body"]), history)
        self.assertEqual(regression["state"], "open")
        self.assertEqual(regression["body"], "original")
        self.assertEqual(self.run_report(self.write_input()), 0)
        self.assertNotIn("/runs/457", trend["body"])

    def test_failed_measurement_rejects_missing_run_and_surfaces_api_errors(self):
        self.assertEqual(self.run_command("failure", "--run-id", "0"), 1)
        self.assertEqual(self.calls, [])
        self.api_error = RuntimeError("offline")
        self.assertEqual(self.run_command("failure", "--run-id", "457"), 1)
        self.assertEqual(self.issues, [])

    def test_creates_trend_issue_when_none_exists(self):
        code = self.run_report(self.write_input())
        self.assertEqual(code, 0)
        trends = self.trend_issues()
        self.assertEqual(len(trends), 1)
        self.assertEqual(trends[0]["title"], perf_report.TREND_TITLE)
        self.assertIn("perf-trend", self.labels)
        self.assertEqual(len(perf_report.parse_history(trends[0]["body"])), 1)
        self.assertEqual(self.regression_issues(), [])

    def test_updates_existing_trend_issue_in_place(self):
        body = perf_report.render_trend_body([rec("2026-12-26")])
        self.add_issue(5, ["perf-trend"], body)
        code = self.run_report(self.write_input("2026-12-27"))
        self.assertEqual(code, 0)
        trends = self.trend_issues()
        self.assertEqual(len(trends), 1)
        self.assertEqual(len(perf_report.parse_history(trends[0]["body"])), 2)
        self.assertEqual(len(self.patched(5)), 1)

    def test_closes_duplicate_trend_issues(self):
        self.add_issue(7, ["perf-trend"], perf_report.render_trend_body([rec("2026-12-25")]))
        self.add_issue(3, ["perf-trend"], perf_report.render_trend_body([rec("2026-12-26")]))
        self.assertEqual(self.run_report(self.write_input("2026-12-27")), 0)
        by_number = {issue["number"]: issue for issue in self.issues}
        self.assertEqual(by_number[7]["state"], "closed")
        self.assertEqual(by_number[3]["state"], "open")
        self.assertEqual(len(perf_report.parse_history(by_number[3]["body"])), 2)

    def test_same_date_rerun_replaces_record(self):
        self.add_issue(5, ["perf-trend"], perf_report.render_trend_body([rec("2026-12-27", help_cold_ms=1.0)]))
        self.assertEqual(self.run_report(self.write_input("2026-12-27", help_cold_ms=12.0)), 0)
        history = perf_report.parse_history(self.trend_issues()[0]["body"])
        self.assertEqual(len(history), 1)
        self.assertEqual(history[0]["help_cold_ms"], 12.0)

    def test_two_consecutive_slow_nights_create_regression_issue(self):
        history = daily([10.0, 10.0, 10.0, 15.0])
        self.add_issue(5, ["perf-trend"], perf_report.render_trend_body(history))
        code = self.run_report(self.write_input("2026-12-05", help_cold_ms=15.0))
        self.assertEqual(code, 0)
        regressions = self.regression_issues()
        self.assertEqual(len(regressions), 1)
        body = regressions[0]["body"]
        self.assertIn("`--help` 冷启动", body)
        self.assertIn("15.000", body)
        self.assertIn("10.000", body)
        self.assertIn("https://github.com/owner/repo/issues/5", body)
        self.assertEqual(regressions[0]["title"], perf_report.REGRESSION_TITLE)

    def test_single_slow_night_does_not_create_regression_issue(self):
        history = daily([10.0, 10.0, 10.0, 15.0])
        self.add_issue(5, ["perf-trend"], perf_report.render_trend_body(history))
        self.assertEqual(self.run_report(self.write_input("2026-12-05", help_cold_ms=10.0)), 0)
        self.assertEqual(self.regression_issues(), [])

    def test_updates_existing_regression_issue(self):
        self.add_issue(5, ["perf-trend"], perf_report.render_trend_body(daily([10.0, 10.0, 10.0, 15.0])))
        self.add_issue(20, ["perf-regression"], "old")
        self.assertEqual(self.run_report(self.write_input("2026-12-05", help_cold_ms=15.0)), 0)
        regressions = self.regression_issues()
        self.assertEqual(len(regressions), 1)
        self.assertEqual(regressions[0]["number"], 20)
        self.assertIn("连续两晚", regressions[0]["body"])

    def test_recovery_closes_regression_issue(self):
        self.add_issue(5, ["perf-trend"], perf_report.render_trend_body(daily([10.0, 10.0, 10.0, 10.0])))
        self.add_issue(20, ["perf-regression"], "old")
        self.assertEqual(self.run_report(self.write_input("2026-12-05", help_cold_ms=10.0)), 0)
        self.assertEqual(self.issues[1]["state"], "closed")
        self.assertEqual(self.issues[1]["state_reason"], "completed")
        self.assertEqual(self.comments[0][0], "issues/20/comments")

    def test_api_error_returns_nonzero(self):
        self.api_error = RuntimeError("boom")
        self.assertEqual(self.run_report(self.write_input()), 1)

    def test_broken_history_returns_nonzero_without_writing(self):
        self.add_issue(5, ["perf-trend"], '<!-- perf-history: [{"date": ] -->')
        self.assertEqual(self.run_report(self.write_input()), 1)
        self.assertEqual(self.patched(5), [])


class WorkflowTests(unittest.TestCase):
    def job(self, text, name):
        match = re.search(rf"(?m)^  {re.escape(name)}:\n((?:(?:    .*|  #.*)?\n)*)", text)
        self.assertIsNotNone(match, name)
        return match.group(0)

    def test_perf_workflow_contract(self):
        text = (WORKFLOWS / "perf.yml").read_text(encoding="utf-8")
        self.assertIn("name: 夜间性能基准", text)
        self.assertIn("\n  schedule:\n", text)
        self.assertIn('- cron: "17 17 * * *"', text)
        self.assertIn("\n  workflow_dispatch:\n", text)
        self.assertIn("default: dev", text)
        self.assertNotIn("pull_request:", text)
        self.assertNotIn("\n  push:", text)
        self.assertNotIn("continue-on-error", text)
        self.assertNotIn("|| true", text)
        self.assertNotIn("|| exit 0", text)
        self.assertIn("  group: perf-nightly\n", text)
        self.assertIn("  cancel-in-progress: false\n", text)
        for key in (
            'RUSTUP_TOOLCHAIN: "1.99.1"',
            'CARGO_INCREMENTAL: "0"',
            'CARGO_PROFILE_RELEASE_LTO: "off"',
            'CARGO_PROFILE_RELEASE_CODEGEN_UNITS: "16"',
            'CARGO_PROFILE_RELEASE_STRIP: "symbols"',
            'CARGO_PROFILE_BENCH_LTO: "off"',
            'CARGO_PROFILE_BENCH_CODEGEN_UNITS: "16"',
            'CARGO_PROFILE_BENCH_STRIP: "symbols"',
        ):
            self.assertIn(key, text)
        for action in re.findall(r"uses:\s*([^\s#]+)", text):
            self.assertRegex(action, r"@[0-9a-f]{40}$", action)
        self.assertEqual(text.count("issues: write"), 1)

        measure = self.job(text, "measure")
        self.assertIn("runs-on: ubuntu-24.04", measure)
        self.assertIn("timeout-minutes: 90", measure)
        self.assertIn("ref: ${{ inputs.ref || 'dev' }}", measure)
        self.assertIn("persist-credentials: false", measure)
        self.assertIn('toolchain: "1.99.1"', measure)
        self.assertNotIn("rust-cache", measure, "夜里的缓存会把白天每个 PR 要用的挤掉")
        self.assertIn("u3_terminal::compiled_binary_startup_latency --ignored --nocapture", measure)
        self.assertIn("--bench alt_screen_bench", measure)
        self.assertIn("alt_screen_large_transcript_bench:: --ignored --nocapture", measure)
        self.assertIn("scripts/perf_report.py collect", measure)
        self.assertIn("--startup-log perf-logs/startup-*.log", measure)
        self.assertIn("--transcript-log perf-logs/transcript-*.log", measure)
        self.assertIn("--streaming-log perf-logs/streaming-*.log", measure)
        self.assertIn("--output perf.json", measure)
        self.assertIn("actions/upload-artifact@cf430e030ddbb5b0abf93d22962f4752f3646cd9", measure)
        upload = measure.split("actions/upload-artifact@", 1)[1]
        self.assertIn("if: ${{ !cancelled() }}", upload)
        self.assertIn("perf-logs/", upload)
        self.assertIn("if-no-files-found: error", upload)

        report = self.job(text, "report")
        self.assertIn("needs: measure", report)
        self.assertIn("runs-on: ubuntu-24.04", report)
        self.assertIn("timeout-minutes: 15", report)
        self.assertIn("issues: write", report)
        self.assertIn("actions/download-artifact@9000827ccba6bdab643e8b6fd33ac0654aef8333", report)
        self.assertIn("scripts/perf_report.py report --input perf.json", report)
        self.assertIn("GH_TOKEN: ${{ github.token }}", report)
        self.assertIn("if: ${{ !cancelled() }}", report)
        self.assertIn("if: needs.measure.result == 'failure'", report)
        self.assertIn('scripts/perf_report.py failure --run-id "$GITHUB_RUN_ID"', report)
        self.assertEqual(report.count("if: needs.measure.result == 'success'"), 2)

    def test_gate_check_has_perf_smoke_job(self):
        text = (WORKFLOWS / "gate-check.yml").read_text(encoding="utf-8")
        smoke = self.job(text, "perf-smoke")
        self.assertIn("needs: changes", smoke)
        self.assertIn("if: needs.changes.outputs.full == 'true'", smoke)
        self.assertIn("runs-on: ubuntu-24.04", smoke)
        self.assertIn("--bench alt_screen_bench -- --smoke", smoke)
        self.assertIn("--bench render_churn_bench -- --smoke", smoke)
        self.assertIn('CARGO_PROFILE_BENCH_LTO: "off"', smoke)
        self.assertIn("CARGO_PROFILE_BENCH_CODEGEN_UNITS", smoke)
        self.assertIn("CARGO_PROFILE_BENCH_STRIP", smoke)
        match = re.search(r"needs: \[(.+)\]", self.job(text, "gate-red"))
        self.assertIsNotNone(match)
        self.assertIn("perf-smoke", [name.strip() for name in match.group(1).split(",")])


if __name__ == "__main__":
    unittest.main()

"""No executable, proxy or provider is started by these tests."""

import hashlib
import io
import json
import os
import shutil
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from decimal import Decimal
from pathlib import Path
from unittest.mock import patch

import system_prompt_ab as ab
import system_prompt_native as native


def evidence():
    return {
        "arm": "A", "repeat": 1, "category": "ask-only", "task": "question",
        "timed_out": False, "exit_code": 0, "budget_exceeded": False,
        "passed": True, "model_calls": 1, "grader_error": None, "provider_errors": [],
        "changed_files": 0, "prompt_tokens": 12, "completion_tokens": 8, "total_tokens": 20,
        "cost_usd": "0.003", "elapsed_ms": 50, "stderr_tail": "private",
        "changed_paths": ["private"], "checks": [{"failure": "private"}],
    }


def metadata():
    return {
        "status": 200, "error": False, "usage_status": "complete", "model": "chosen",
        "instructions_sha256": "a" * 64, "text_chars": 10, "tool_calls": [],
        "stop_reason": "stop",
    }


class NativeComparison(unittest.TestCase):
    def test_grade_needs_nonempty_consistent_checks(self):
        good = {"id": "unchanged", "passed": True, "failure": None}
        bad = {"id": "answer", "passed": False, "failure": "missing"}
        for checks in ([], [None], [good, good], [dict(good, id="")], [dict(good, passed=1)],
                       [dict(good, failure="failed")], [good, bad]):
            with self.subTest(checks=checks):
                self.assertFalse(native.valid_grade({"passed": True, "checks": checks}, 0))
        self.assertFalse(native.valid_grade({"passed": False, "checks": [good]}, 1))
        self.assertFalse(native.valid_grade({"passed": False, "checks": [dict(bad, failure="")]}, 1))
        self.assertFalse(native.valid_grade({"passed": True, "checks": [good]}, 1))
        self.assertTrue(native.valid_grade({"passed": True, "checks": [good]}, 0))
        self.assertTrue(native.valid_grade({"passed": False, "checks": [good, bad]}, 1))

    def test_error_metadata_stops_further_calls_even_with_complete_usage(self):
        usage = {"prompt_tokens": 7, "completion_tokens": 2}
        result = {"model": "chosen", "usage": usage, "choices": [
            {"finish_reason": "stop", "message": {"content": "ok"}},
        ]}
        chunk = dict(result, choices=[{"finish_reason": "stop", "delta": {"content": "ok"}}])
        stream = b"data: " + json.dumps(chunk).encode() + b"\n\n"
        for status, content_type, raw in (
            (500, "application/json", json.dumps(result).encode()),
            (200, "application/json", json.dumps(dict(result, error={"message": "private"})).encode()),
            (200, "text/event-stream", stream + b'data: {"error":{"message":"private"}}\n\n'),
            (200, "text/event-stream", b'event: error\ndata: private\n\n' + stream),
            (200, "text/event-stream", stream + b'data: {"type":"error"}\n\n'),
        ):
            with self.subTest(status=status, content_type=content_type):
                tariff = dict.fromkeys(("input", "output", "cacheRead"), Decimal(1))
                proxy = ab.RealProxy("", "", "chosen", tariff, None, native_build=True)
                proxy.record_response("/", status, content_type, raw, "a" * 64)
                self.assertIn("provider_error", proxy.errors)
                self.assertEqual(proxy.requests[0]["usage_status"], "complete")
                self.assertGreater(proxy.spent, 0)
                self.assertNotIn("private", json.dumps(proxy.requests))
                self.assertEqual(proxy.forward("/", {}, b"")[0], 502)
                row = native.native_row(
                    dict(evidence(), provider_errors=proxy.errors), proxy.requests, "chosen", "ok"
                )
                self.assertFalse(row["passed"])
                self.assertTrue(row["usage_unknown"])
                self.assertEqual(row["invalid_reason"], "provider_error")

    def test_no_injection(self):
        command = ab.trial_command(Path("build"), "question", None, Path("injected"))
        self.assertEqual(command[-2:], ["-p", "question"])
        self.assertFalse({"--system-prompt", "--append-system-prompt", "injected"} & set(command))
        for flag in ("--system-prompt", "--append-system-prompt"):
            old = ab.trial_command(Path("build"), "question", flag, Path("injected"))
            self.assertEqual(old[-4:-2], [flag, "injected"])

    def test_digest_excludes_user_messages_and_identifies_model(self):
        def digest(user, system, model="chosen"):
            body = {"model": model, "messages": [
                {"role": "developer", "content": system},
                {"role": "user", "content": user},
            ]}
            return native.request_digest(json.dumps(body).encode(), "chosen")

        self.assertEqual(digest("a", "one"), digest("b", "one"))
        self.assertNotEqual(digest("a", "one"), digest("a", "two"))
        self.assertIsNone(digest("a", "one", "other"))
        self.assertIsNone(digest("a", ""))

    def test_grader_success_alone_cannot_pass(self):
        for field, value in (
            ("timed_out", True), ("exit_code", 1), ("budget_exceeded", True),
            ("provider_errors", ["private"]), ("grader_error", "private"),
        ):
            with self.subTest(field=field):
                row = native.native_row({**evidence(), field: value}, [metadata()], "chosen", "ok")
                self.assertFalse(row["passed"])
                self.assertNotIn("private", json.dumps(row))
        for changes in (
            {"status": 500}, {"error": True}, {"text_chars": 0}, {"stop_reason": "length"},
            {"tool_calls": [{}]}, {"model": "other"}, {"instructions_sha256": None},
            {"usage_status": "missing"},
        ):
            with self.subTest(changes=changes):
                self.assertFalse(native.native_row(
                    evidence(), [{**metadata(), **changes}], "chosen", "ok"
                )["passed"])
        self.assertFalse(native.native_row(evidence(), [], "chosen", "ok")["passed"])
        self.assertFalse(native.native_row(evidence(), [metadata()], "chosen", " ")["passed"])
        good = native.native_row(evidence(), [metadata()], "chosen", "private")
        self.assertTrue(good["passed"])
        self.assertNotIn("private", json.dumps(good))

    def test_pairs_count_complete_trials_but_charge_all_attempts(self):
        tasks = [{"id": "question", "category": "ask-only"}]
        row = native.native_row(evidence(), [metadata()], "chosen", "ok")
        rows = [row, dict(row, arm="B", passed=False), dict(row, repeat=2),
                dict(row, arm="B", repeat=3, passed=False, invalid_reason="timeout")]
        result = native.paired_results(tasks, 3, list(reversed(rows)))
        self.assertFalse(result["complete"])
        self.assertEqual(result["pairs"][1]["B"], "skipped")
        self.assertEqual(result["pairs"][2]["B"], "timeout")
        self.assertEqual(result["categories"]["ask-only"], {
            "paired": 1, "incomplete": 2, "passed": {"A": 1, "B": 0},
            "cost_usd": {"A": "0.006", "B": "0.006"},
        })
        self.assertTrue(native.paired_results(tasks, 1, rows[:2])["complete"])

    def builds(self):
        # Hash existing executables as files. The runner must stop before executing either.
        args = []
        for arm, path in (("a", sys.executable), ("b", shutil.which("git"))):
            digest = hashlib.sha256(Path(path).read_bytes()).hexdigest()
            args += [f"--cli-{arm}", path, f"--sha256-{arm}", digest]
        return args

    def test_hash_mismatch_and_ambiguous_modes_rejected(self):
        argv = self.builds()
        for args in (argv[:4], argv[:-1] + ["0" * 64], argv[:-1] + [argv[3]],
                     argv + ["--fake"], argv + ["--cli", "other"], argv + ["--prompt-a", ""]):
            with self.subTest(args=args), self.assertRaises(ValueError):
                native.resolve_builds(ab.build_parser().parse_args(args))

    def test_estimate_decline_and_zero_budget_do_not_start_trials(self):
        builds = self.builds()
        with tempfile.TemporaryDirectory() as directory, patch.dict(os.environ, {
            "KIANA_EVAL_API_KEY": "private", "KIANA_EVAL_BASE_URL": "http://localhost:1",
        }, clear=True), patch.object(ab, "run_trial", side_effect=AssertionError("unexpected trial")):
            output = Path(directory) / "report.json"
            suite = Path(directory) / "private"
            suite.mkdir()
            tasks = []
            for task in ab.load_tasks(ab.REPO_ROOT / "evals/suites/system-prompt"):
                if task["category"] == "ask-only":
                    destination = suite / task["id"]
                    destination.mkdir()
                    shutil.copyfile(task["_dir"] / "task.json", destination / "task.json")
                    tasks.append({"id": task["id"], "path": task["id"]})
            (suite / "suite.json").write_text(json.dumps({"tasks": tasks}))
            args = builds + [
                "--suite", str(suite),
                "--model", "chosen", "--input-price-usd-per-million", "1",
                "--output-price-usd-per-million", "2", "--output", str(output),
                "--category", "ask-only",
            ]
            with patch("builtins.input", return_value="n"), redirect_stdout(io.StringIO()) as log:
                self.assertEqual(ab.main(args), 1)
                self.assertIn("estimated cost:", log.getvalue())
                self.assertFalse(output.exists())
            with patch("builtins.input", return_value="y"), redirect_stdout(io.StringIO()):
                self.assertEqual(ab.main(args + ["--max-cost-usd", "0"]), 1)
            report = json.loads(output.read_text())
            self.assertEqual(report["skipped_trials"], 12)
            self.assertEqual(report["categories"]["ask-only"]["incomplete"], 6)
            self.assertEqual(report["suite"], "system-prompt")
            self.assertIsNone(report["system_flag"])
            self.assertTrue(report["budget_stopped"])
            self.assertFalse(report["complete"])
            self.assertEqual(report["summary"]["B"]["binary_sha256"], args[7])
            self.assertNotIn("private", json.dumps(report))

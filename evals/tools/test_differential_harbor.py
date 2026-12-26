"""Exercise the runner CLI without Docker, Harbor, or a model endpoint."""

from __future__ import annotations

import io
import json
import os
import subprocess
import sys
import tempfile
import unittest
from contextlib import ExitStack, redirect_stderr, redirect_stdout
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import run_differential_harbor as runner


class DifferentialRunnerTests(unittest.TestCase):
    def setUp(self):
        stack = ExitStack()
        self.addCleanup(stack.close)
        root = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        for task in ("smoke", "new-task"):
            (root / task).mkdir()
            (root / task / "task.toml").write_text("schema_version = '1.1'")
        binary = root / "binary"
        binary.write_bytes(b"runner test")
        stack.enter_context(patch.dict(os.environ, {"KIANA_BINARY": str(binary)}))
        self.plan_path = root / "runs" / "pilot" / "trial_plan.json"
        self.stdout = stack.enter_context(redirect_stdout(io.StringIO()))
        self.stderr = stack.enter_context(redirect_stderr(io.StringIO()))
        self.argv = [
            "run_differential_harbor.py", "--dataset", str(root),
            "--data-root", str(root), "--run-id", "pilot", "--env-file", "",
            "--agents", "kiana,claude-code", "--task", "smoke", "--k", "1",
        ]
        stack.enter_context(patch.object(sys, "argv", self.argv))
        stack.enter_context(patch.object(runner, "wait_wiretap_ready"))
        stack.enter_context(patch.object(runner, "check_disk_guard"))
        opener = stack.enter_context(patch.object(runner.urllib.request, "build_opener")).return_value
        opener.open.return_value.__enter__.return_value.status = 200
        self.wiretap = stack.enter_context(patch.object(subprocess, "Popen")).return_value
        self.run = stack.enter_context(patch.object(subprocess, "run"))

    def fake_harbor(self, cmd, **kwargs):
        if cmd[0] != "harbor":
            return
        job = Path(cmd[cmd.index("--jobs-dir") + 1])
        product = job.parent.name
        dataset = Path(cmd[cmd.index("-p") + 1])
        task = cmd[cmd.index("-i") + 1]
        result = {
            "task_id": {"path": str(dataset / task)}, "task_name": f"terminal-bench/{task}",
            "finished_at": "2026-11-30T18:00:00Z",
            "trial_name": "smoke__harbor", "agent_info": {"name": product},
            "verifier_result": {"rewards": {"reward": 1 if product == "kiana" else 0.5}},
            "agent_result": {"cost_usd": 0.01 if product == "kiana" else None},
        }
        path = job / "timestamp" / "smoke__harbor" / "result.json"
        path.parent.mkdir(parents=True)
        path.write_text(json.dumps(result))
        return path

    def report(self):
        return json.loads((self.plan_path.parent / "triage" / "execution_report.json").read_text())

    def test_distinct_repeat_jobs_and_idempotent_resume(self):
        self.argv.extend(["--prune-images-each-batch", "--k", "2"])
        self.run.side_effect = self.fake_harbor
        self.assertEqual(runner.main(), 0)
        commands = [call.args[0] for call in self.run.call_args_list]
        self.assertEqual([cmd[0] for cmd in commands], ["harbor"] * 4 + [sys.executable])
        report = self.report()
        self.assertEqual(report["first"]["planned"], 4)
        self.assertEqual(report["first"]["outcomes"], {"passed": 2, "failed": 2})
        self.assertEqual(report["first"]["known_cost_usd"], 0.02)
        self.assertIsNone(report["first"]["complete_cost_usd"])
        for trial in report["trials"]:
            receipt, = trial["attempts"]
            self.assertIn(trial["trial_id"], Path(receipt["evidence"]).parts)
            self.assertEqual(receipt["raw_reward"], 1 if trial["product"] == "kiana" else 0.5)
        self.run.reset_mock()
        self.assertEqual(runner.main(), 0)
        self.assertEqual(len(self.run.call_args_list), 1)
        self.assertEqual(self.run.call_args.args[0][1], str(runner.TRIAGE_SCRIPT))
        self.assertEqual(self.report(), report)

    def test_failed_harbor_stops_schedule_and_closes_wiretap(self):
        self.run.side_effect = subprocess.CalledProcessError(17, ["harbor", "run"])
        self.assertEqual(runner.main(), 17)
        self.run.assert_called_once()
        self.wiretap.terminate.assert_called_once()
        self.wiretap.wait.assert_called_once_with(timeout=5)
        self.assertEqual(self.report()["first"]["outcomes"], {"unclassified_error": 1, "not_started": 1})
        self.assertEqual(self.report()["trials"][0]["attempts"][0]["harbor_exit"], 17)
        self.assertIn("harbor exited 17", self.stderr.getvalue())
        self.assertNotIn("[runner] complete", self.stdout.getvalue())

    def test_failed_triage_cannot_report_completion(self):
        def fail_triage(cmd, **kwargs):
            if cmd[0] == "harbor":
                return self.fake_harbor(cmd, **kwargs)
            raise subprocess.CalledProcessError(2, cmd)
        self.run.side_effect = fail_triage
        self.assertEqual(runner.main(), 2)
        self.assertIn("triage_engine.py exited 2", self.stderr.getvalue())
        self.assertNotIn("[runner] complete", self.stdout.getvalue())

    def test_reward_missing_or_identity_mismatch_never_passes(self):
        def invalid_result(cmd, **kwargs):
            path = self.fake_harbor(cmd, **kwargs)
            data = json.loads(path.read_text())
            if data["agent_info"]["name"] == "kiana":
                data["task_id"]["path"] += "-different"
            else:
                data["verifier_result"] = None
            path.write_text(json.dumps(data))
        self.run.side_effect = invalid_result
        self.assertEqual(runner.main(), 1)
        self.assertEqual(self.report()["first"]["outcomes"], {"unclassified_error": 1, "not_started": 1})
        self.run.reset_mock()
        self.assertEqual(runner.main(), 1)
        self.assertEqual(self.run.call_count, 1)
        self.assertEqual(self.report()["first"]["outcomes"], {"unclassified_error": 1, "missing_reward": 1})

    def test_observed_agent_timeout_retains_cost_and_original_exception(self):
        def timed_out(cmd, **kwargs):
            if cmd[0] != "harbor":
                return
            path = self.fake_harbor(cmd, **kwargs)
            data = json.loads(path.read_text())
            data.update(exception_info={"exception_type": "AgentTimeoutError"}, verifier_result=None)
            path.write_text(json.dumps(data))
        self.run.side_effect = timed_out
        self.assertEqual(runner.main(), 0)
        report = self.report()
        self.assertEqual(report["first"]["outcomes"], {"agent_timeout": 2})
        self.assertEqual(report["first"]["known_cost_usd"], 0.01)
        self.assertEqual(report["first"]["passed_per_planned"], 0.0)
        self.assertIsNone(report["first"]["complete_cost_usd"])

    def test_product_error_preserves_verifier_score_without_autonomous_pass(self):
        def product_error(cmd, **kwargs):
            path = self.fake_harbor(cmd, **kwargs)
            if path:
                data = json.loads(path.read_text())
                data["agent_result"]["metadata"] = {"termination_reason": "error_during_execution"}
                path.write_text(json.dumps(data))
        self.run.side_effect = product_error
        self.assertEqual(runner.main(), 0)
        report = self.report()
        self.assertEqual(report["first"]["outcomes"], {"product_error": 2})
        self.assertEqual(report["trials"][0]["attempts"][0]["raw_reward"], 1)

    def test_multiple_results_under_one_id_are_reported_as_ambiguous(self):
        def duplicate_result(cmd, **kwargs):
            path = self.fake_harbor(cmd, **kwargs)
            duplicate = path.parent.parent / "extra" / "result.json"
            duplicate.parent.mkdir()
            duplicate.write_bytes(path.read_bytes())
        self.run.side_effect = duplicate_result
        self.assertEqual(runner.main(), 1)
        receipt = self.report()["trials"][0]["attempts"][0]
        self.assertIn("observed 2", receipt["error"])
        self.assertIsNone(receipt["reward"])

    def test_resume_refuses_mutated_task_snapshot(self):
        self.argv.append("--dry-run")
        self.assertEqual(runner.main(), 0)
        root = self.plan_path.parent.parent.parent
        (root / "smoke" / "task.toml").write_text("changed task config")
        with self.assertRaises(SystemExit):
            runner.main()
        self.run.assert_not_called()

    def test_ultra_uses_explicit_max_and_freezes_model_profile(self):
        self.argv.extend(["--model", "workbuddy/glm-5.3-flash", "--reasoning-effort", "ultra", "--dry-run"])
        self.assertEqual(runner.main(), 0)
        manifest = json.loads((self.plan_path.parent / "run_manifest.json").read_bytes())
        self.assertEqual(manifest["reasoning_effort_requested"], "ultra")
        self.assertEqual(manifest["reasoning_effort_effective"], "max")
        self.assertEqual(len(manifest["gateway_models_sha256"]), 64)
        self.assertIn("reasoning_effort=max", self.stdout.getvalue())

    def test_unlisted_model_or_reasoning_level_is_rejected_before_a_job(self):
        self.argv.append("--dry-run")
        for model, effort in (("unexpected-model", "low"), ("workbuddy/glm-5.3-flash", "none"),
                              ("workbuddy/deepseek-v4.1-flash", "medium")):
            with self.subTest(model=model, effort=effort):
                self.argv.extend(["--model", model, "--reasoning-effort", effort])
                with self.assertRaises(SystemExit) as error:
                    runner.main()
                self.assertEqual(error.exception.code, 2)
        self.run.assert_not_called()

    def test_task_tier_reads_task_timeout_and_records_tier_in_manifest_and_attempts(self):
        root = self.plan_path.parent.parent.parent
        (root / "smoke" / "task.toml").write_text(
            "schema_version = '1.1'\n\n[agent]\ntimeout_sec = 3600\n"
        )
        self.assertEqual(runner.read_task_timeout(root, "smoke"), 3600)
        self.assertIsNone(runner.read_task_timeout(root, "new-task"))
        self.argv = [
            "run_differential_harbor.py", "--dataset", str(root),
            "--data-root", str(root), "--run-id", "pilot", "--env-file", "",
            "--agents", "kiana", "--task", "smoke", "--k", "1",
            "--eval-tier", "task", "--max-cost-usd", "0.01",
        ]
        with patch.object(sys, "argv", self.argv):
            self.run.side_effect = self.fake_harbor
            self.assertEqual(runner.main(), 0)

        manifest = json.loads((self.plan_path.parent / "run_manifest.json").read_text())
        self.assertEqual(manifest["eval_tier"], "task")
        self.assertEqual(manifest["max_cost_usd"], 0.01)
        self.assertEqual(manifest["task_timeouts"], {"smoke": 3600})
        plan = json.loads(self.plan_path.read_text())
        self.assertEqual({trial["eval_tier"] for trial in plan["trials"]}, {"task"})
        attempts = [
            json.loads(line)
            for line in (self.plan_path.parent / "attempts.jsonl").read_text().splitlines()
        ]
        self.assertEqual([row["eval_tier"] for row in attempts], ["task"])

        cmd, env = runner.build_harbor_cmd(
            "kiana", root, ["smoke"], self.plan_path.parent / "job",
            "workbuddy/deepseek-v4.1-flash", "http://host.docker.internal:3426",
            1, 1, "ANTHROPIC_AUTH_TOKEN", "OPENAI_API_KEY", "openai_responses",
            1.5, "low", 60, "trial-1",
            eval_tier="task", task_timeout_sec=3600, max_cost_usd=0.01,
            wiretap_dir=self.plan_path.parent / "wiretap",
        )
        self.assertEqual(env["KIANA_TIER"], "task")
        self.assertEqual(env["KIANA_TASK_TIMEOUT_SEC"], "3600")
        self.assertNotIn("KIANA_MAX_TURNS", env)
        self.assertEqual(env["KIANA_MAX_COST_USD"], "0.01")
        self.assertEqual(env["KIANA_WIRETAP_DIR"], str(self.plan_path.parent / "wiretap"))
        self.assertEqual(env["KIANA_THINKING"], "low")

    def test_task_tier_rejects_task_without_timeout(self):
        self.argv.extend(["--eval-tier", "task", "--dry-run"])
        with self.assertRaises(SystemExit) as error:
            runner.main()
        self.assertEqual(error.exception.code, 2)
        self.assertIn("timeout_sec", self.stderr.getvalue())
        self.run.assert_not_called()

    def test_max_cost_must_be_positive(self):
        for value in ("0", "-1", "nan"):
            with self.subTest(value=value):
                argv = self.argv + ["--max-cost-usd", value, "--dry-run"]
                with patch.object(sys, "argv", argv):
                    with self.assertRaises(SystemExit) as error:
                        runner.main()
                self.assertEqual(error.exception.code, 2)
        self.run.assert_not_called()

    def test_dry_run_freezes_matrix_and_refuses_to_overwrite_changed_tasks(self):
        self.argv.append("--dry-run")
        self.assertEqual(runner.main(), 0)
        first_plan = self.plan_path.read_bytes()
        trials = json.loads(first_plan)["trials"]
        self.assertEqual(len(trials), 2)
        self.assertEqual({trial["product"] for trial in trials}, {"kiana", "claude-code"})
        self.assertEqual({trial["task"] for trial in trials}, {"smoke"})
        self.argv.extend(["--task", "new-task"])
        with self.assertRaises(SystemExit) as error:
            runner.main()
        self.assertEqual(error.exception.code, 2)
        self.assertEqual(self.plan_path.read_bytes(), first_plan)
        self.run.assert_not_called()


if __name__ == "__main__":
    unittest.main()

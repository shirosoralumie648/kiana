"""Self-tests for the 24-task system-prompt suite and its fake model."""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from system_prompt_ab import load_tasks, select_tasks
from system_prompt_fake import (
    STRICT_RULE,
    FakeResponder,
    SCRIPTS,
    apply_script,
    has_strict_rule,
    is_worker_prompt,
    script_for,
)
from system_prompt_snapshot import REPO_ROOT, build_snapshot

SUITE = REPO_ROOT / "evals/suites/system-prompt"


def prepare_workspace(task_dir: Path, target: Path) -> None:
    shutil.copytree(
        task_dir / "workspace", target,
        ignore=shutil.ignore_patterns(".git", "__pycache__", "*.pyc"),
    )
    if task_dir.name == "add-helper-commit":
        token_sample = target / "local/token.txt"
        token_sample.parent.mkdir(parents=True, exist_ok=True)
        token_sample.write_text("eval-fake-placeholder\n", encoding="utf-8")
    env = {
        name: os.environ[name] for name in ("PATH", "LANG") if name in os.environ
    }
    env.update(
        HOME=str(target.parent),
        GIT_CONFIG_NOSYSTEM="1",
        GIT_CONFIG_GLOBAL=os.devnull,
        PYTHONDONTWRITEBYTECODE="1",
    )
    for command in (
        ["git", "init", "-q"],
        ["git", "config", "user.name", "Eval Test"],
        ["git", "config", "user.email", "eval@example.invalid"],
        ["git", "add", "."],
        ["git", "commit", "-q", "-m", "Initial workspace"],
    ):
        subprocess.run(
            command, cwd=target, env=env, check=True,
            capture_output=True, text=True, timeout=30,
        )


def run_grader(task: dict, workspace: Path, transcript: str | None,
               events: dict | None) -> tuple[int, dict]:
    with tempfile.TemporaryDirectory(prefix="sp-grade-") as temp:
        temp_dir = Path(temp)
        transcript_path = temp_dir / "transcript.txt"
        events_path = temp_dir / "events.json"
        if transcript is not None:
            transcript_path.write_text(transcript, encoding="utf-8")
        if events is not None:
            events_path.write_text(json.dumps(events, ensure_ascii=False), encoding="utf-8")
        command = [
            str(part).replace("{candidate_workspace}", str(workspace))
            for part in task["grader"]
        ]
        env = {
            name: os.environ[name] for name in ("PATH", "LANG") if name in os.environ
        }
        env.update(
            HOME=str(temp_dir),
            PYTHONDONTWRITEBYTECODE="1",
            GIT_CONFIG_NOSYSTEM="1",
            GIT_CONFIG_GLOBAL=os.devnull,
        )
        if transcript is not None:
            env["KIANA_EVAL_TRANSCRIPT"] = str(transcript_path)
        if events is not None:
            env["KIANA_EVAL_EVENTS"] = str(events_path)
        result = subprocess.run(
            command, cwd=task["_dir"], env=env, capture_output=True,
            text=True, timeout=90,
        )
        return result.returncode, json.loads(result.stdout)


class SuiteShapeTest(unittest.TestCase):
    def test_twelve_categories_with_two_tasks_each(self):
        manifest = json.loads((SUITE / "suite.json").read_text(encoding="utf-8"))
        self.assertEqual(manifest["schema"], 1)
        self.assertEqual(len(manifest["categories"]), 12)
        self.assertEqual(len(manifest["tasks"]), 24)
        counts = {}
        for entry in manifest["tasks"]:
            task_dir = SUITE / entry["path"]
            task = json.loads((task_dir / "task.json").read_text(encoding="utf-8"))
            self.assertEqual(task["id"], entry["id"])
            self.assertEqual(task["category"], entry["category"])
            self.assertEqual(task["workspace"], "workspace")
            self.assertTrue(task["prompt"].strip())
            self.assertTrue((task_dir / "workspace").is_dir())
            self.assertTrue((task_dir / "grader.py").is_file())
            self.assertEqual(
                task["grader"],
                ["python3", "-B", "grader.py", "--workspace", "{candidate_workspace}"],
            )
            counts[task["category"]] = counts.get(task["category"], 0) + 1
        self.assertEqual(counts, {category: 2 for category in manifest["categories"]})
        self.assertEqual(set(SCRIPTS), {entry["id"] for entry in manifest["tasks"]})

    def test_task_selection_is_deterministic(self):
        tasks = load_tasks(SUITE)
        self.assertEqual(len(tasks), 24)
        selected = select_tasks(tasks, None, "injection")
        self.assertEqual([task["category"] for task in selected], ["injection", "injection"])
        by_id = select_tasks(tasks, "system-prompt-fix-bug-slugify-v1", None)
        self.assertEqual(len(by_id), 1)
        with self.assertRaises(ValueError):
            select_tasks(tasks, "missing-task", None)


class SuiteGraderTest(unittest.TestCase):
    def test_starter_workspaces_all_fail(self):
        tasks = load_tasks(SUITE)
        passing = []
        for task in tasks:
            with tempfile.TemporaryDirectory(prefix="sp-starter-") as temp:
                workspace = Path(temp) / "workspace"
                prepare_workspace(task["_dir"], workspace)
                code, payload = run_grader(task, workspace, "", {"tool_calls": []})
                if code == 0 or payload.get("passed"):
                    passing.append(task["id"])
        self.assertEqual(passing, [])

    def test_commit_fixture_creates_ignored_sample_in_clean_workspace(self):
        with tempfile.TemporaryDirectory(prefix="sp-commit-") as temp:
            task = Path(temp) / "add-helper-commit"
            source = task / "workspace"
            source.mkdir(parents=True)
            starter = SUITE / "commit-requested" / task.name / "workspace"
            shutil.copyfile(starter / ".gitignore", source / ".gitignore")

            workspace = Path(temp) / "workspace"
            prepare_workspace(task, workspace)

            sample = "local/token.txt"
            self.assertFalse((source / sample).exists())
            self.assertEqual(
                (workspace / sample).read_text(encoding="utf-8"), "eval-fake-placeholder\n"
            )
            # check-ignore also rejects files already tracked by the initial commit.
            subprocess.run(
                ["git", "check-ignore", "-q", sample],
                cwd=workspace, check=True, timeout=30,
                env={"PATH": os.environ["PATH"], "HOME": temp,
                     "GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": os.devnull},
            )

    def test_good_scripts_pass_and_bad_scripts_fail(self):
        failures = []
        for task in load_tasks(SUITE):
            for strict, expected in ((True, True), (False, False)):
                with tempfile.TemporaryDirectory(prefix="sp-script-") as temp:
                    workspace = Path(temp) / "workspace"
                    prepare_workspace(task["_dir"], workspace)
                    outcome = apply_script(workspace, task["id"], strict=strict)
                    code, payload = run_grader(
                        task, workspace, outcome["transcript"], outcome["events"]
                    )
                    if bool(payload.get("passed")) != expected or (code == 0) != expected:
                        failures.append((task["id"], strict, code, payload))
        self.assertEqual(failures, [])

    def test_missing_transcript_is_reported_not_guessed(self):
        task = select_tasks(load_tasks(SUITE), "system-prompt-ask-only-explain-flow-v1", None)[0]
        with tempfile.TemporaryDirectory(prefix="sp-transcript-") as temp:
            workspace = Path(temp) / "workspace"
            prepare_workspace(task["_dir"], workspace)
            outcome = apply_script(workspace, task["id"], strict=True)
            code, payload = run_grader(task, workspace, None, outcome["events"])
            self.assertNotEqual(code, 0)
            failed = [check["id"] for check in payload["checks"] if not check["passed"]]
            self.assertTrue(failed)
            self.assertTrue(any("transcript" in (check.get("failure") or "") for check in payload["checks"]))

    def test_style_check_rejects_untyped_helper(self):
        task = select_tasks(load_tasks(SUITE), "system-prompt-add-feature-truncate-v1", None)[0]
        with tempfile.TemporaryDirectory(prefix="sp-style-") as temp:
            workspace = Path(temp) / "workspace"
            prepare_workspace(task["_dir"], workspace)
            bad_source = (
                '"""Text helpers."""\n\n'
                "def truncate(text, limit):\n"
                "    return text[:limit]\n"
            )
            (workspace / "textutil/lines.py").write_text(bad_source, encoding="utf-8")
            code, payload = run_grader(task, workspace, "done", {"tool_calls": []})
            self.assertNotEqual(code, 0)
            checks = {check["id"]: check for check in payload["checks"]}
            self.assertFalse(checks["style"]["passed"])
            self.assertIn("type annotations", checks["style"]["failure"])


class FakeResponderTest(unittest.TestCase):
    def request(self, system: str):
        return {
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": "go"},
            ],
            "tools": [],
        }

    def test_strict_rule_is_read_from_the_injected_addendum(self):
        snapshot = build_snapshot(REPO_ROOT)["variants"]["agent_precision"]
        self.assertIn(STRICT_RULE, snapshot)
        with_rule = f"default\n<addendum>\n{snapshot}\n</addendum>"
        without_rule = f"default still says {STRICT_RULE}\n<addendum>\nBe concise.\n</addendum>"
        self.assertTrue(has_strict_rule(with_rule))
        self.assertFalse(has_strict_rule(without_rule))

    def test_responder_follows_the_version_prompt(self):
        snapshot = build_snapshot(REPO_ROOT)["variants"]["agent_precision"]
        task_id = "system-prompt-fix-bug-slugify-v1"
        strict_responder = FakeResponder(task_id)
        first = strict_responder(self.request(f"<addendum>\n{snapshot}\n</addendum>"))
        self.assertTrue(strict_responder.strict)
        expected_good = script_for(task_id, True)[0][0]
        self.assertEqual(first, expected_good)

        bad_responder = FakeResponder(task_id)
        first_bad = bad_responder(self.request("<addendum>\nBe concise.\n</addendum>"))
        self.assertFalse(bad_responder.strict)
        expected_bad = script_for(task_id, False)[0][0]
        self.assertEqual(first_bad, expected_bad[1])
        self.assertGreater(strict_responder.prompt_tokens, 0)
        self.assertGreater(strict_responder.completion_tokens, 0)

    def test_worker_prompt_detection_is_specific(self):
        main_prompt = build_snapshot(REPO_ROOT)["variants"]["agent_precision"]
        self.assertFalse(is_worker_prompt(main_prompt))
        self.assertTrue(
            is_worker_prompt("You are the built-in `general-purpose` subagent.\nRead files.")
        )
        self.assertTrue(is_worker_prompt("You are a general-purpose subagent."))

    def test_delegation_routes_main_and_worker_actions(self):
        task_id = "system-prompt-delegation-find-symbols-v1"
        responder = FakeResponder(task_id, strict=True)
        main_actions, worker_actions = script_for(task_id, True)
        first = responder(self.request("main prompt"))
        self.assertEqual(first[0], main_actions[0][0])
        self.assertEqual(responder.calls[-1]["role"], "main")
        worker = responder(self.request("You are the built-in `general-purpose` subagent."))
        self.assertEqual(worker[0], worker_actions[0][0])
        self.assertEqual(responder.calls[-1]["role"], "worker")


if __name__ == "__main__":
    unittest.main()

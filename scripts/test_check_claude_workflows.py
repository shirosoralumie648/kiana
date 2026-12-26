import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

import devloop
import lane_guard


class WorkflowTests(unittest.TestCase):
    def test_workflows_with_made_up_agents(self):
        done = subprocess.run(["node", "--test", "scripts/workflow_simulation.mjs"], cwd=devloop.ROOT,
                              capture_output=True, encoding="utf-8")
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)

    def test_pages_and_scripts_named_in_prompts_exist(self):
        for file in sorted((devloop.ROOT / ".claude").glob("workflows/*.js")):
            for name in re.findall(r"\b(?:docs|scripts)/[\w./-]+\.(?:md|py|mjs)\b", file.read_text(encoding="utf-8")):
                with self.subTest(f"{file.name}: {name}"):
                    self.assertTrue((devloop.ROOT / name).is_file())

    def test_the_wiki_lists_the_paths_that_a_trial_walks(self):
        page = (devloop.ROOT / "docs/wiki/product/users-and-experience.md").read_text(encoding="utf-8")
        rows = re.findall(r"^\| (U\d+) \|(.+)\|$", page, re.M)
        self.assertEqual([number for number, _ in rows], [f"U{i + 1}" for i in range(len(rows))])
        self.assertGreater(len(rows), 1)
        for number, row in rows:
            cells = [cell.strip() for cell in row.split("|")]
            self.assertTrue(len(cells) == 4 and all(cells), number)


class GuardTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name).resolve()
        self.lanes = self.root / ".claude" / "worktrees"
        (self.lanes / "batch").mkdir(parents=True)
        for name, value in (("ROOT", self.root), ("LANES", self.lanes)):
            patch = mock.patch.object(lane_guard, name, value)
            patch.start()
            self.addCleanup(patch.stop)

    def ask(self, agent="workflow-subagent", **given):
        return lane_guard.refusal({"agent_type": agent, "cwd": str(self.root), "tool_input": given})

    def test_files_can_only_change_in_a_worktree(self):
        self.assertIn("主目录", self.ask(file_path=str(self.root / "README.md")))
        self.assertIn("主目录", self.ask(file_path="crates/a.rs"))
        self.assertIn("主目录", self.ask(file_path=str(self.lanes / "lane-1/../../../README.md")))
        self.assertIn("主目录", self.ask(notebook_path=str(self.root / "a.ipynb")))
        self.assertIsNone(self.ask(file_path=str(self.lanes / "lane-1/README.md")))
        self.assertIsNone(self.ask(file_path="/tmp/kiana-try/a.txt"))

    def test_commands_that_change_the_main_folder_are_refused(self):
        lane = self.lanes / "lane-1"
        for command in ("git commit -qm x", "git -c user.name=x commit", f"git -C {self.root} add .", "cargo test -p a",
                        "python3 scripts/precheck.py", f"cd {lane} && ls; cd {self.root} && git stash", "ls && git switch dev",
                        f"cd {lane}\ncd ../../.. && cargo build"):
            with self.subTest(command):
                self.assertIn("主目录", self.ask(command=command) or "")
        for command in (f"cd {lane} && git add -A && git commit -qm x", f"git -C {lane} commit -qm x", f'cd "{lane}" && cargo test',
                        f"cd {self.lanes}/batch && python3 scripts/lane.py ../lane-1 -b task/1", "git log --oneline", "git status",
                        "git fetch origin dev", "git worktree list", "cd /tmp/try && git commit -qm x", "rg 'fn main' crates", "cargo metadata"):
            with self.subTest(command):
                self.assertIsNone(self.ask(command=command))

    def test_nothing_leaves_the_machine(self):
        lane = f"cd {self.lanes}/lane-1 && "
        for command in ("git push", "git push -u origin task/1", "gh pr create --draft", "gh issue close 3", "gh api repos/a/b/issues -X POST -f title=x",
                        "gh api --method PATCH repos/a/b/issues/3", "gh release create v1"):
            with self.subTest(command):
                self.assertIn("主对话", self.ask(command=lane + command) or "")
        for command in ("gh api repos/a/b/issues/3", "gh issue view 3", "gh pr diff 3", "gh api -X GET search/issues -f q=x"):
            with self.subTest(command):
                self.assertIsNone(self.ask(command=lane + command))

    def test_other_work_is_left_alone(self):
        for agent in (None, "general-purpose"):
            self.assertIsNone(self.ask(agent=agent, command="git push"))
            self.assertIsNone(self.ask(agent=agent, file_path="README.md"))
        (self.lanes / "batch").rmdir()
        self.assertIsNone(self.ask(command="git commit -qm x"))

    def test_the_settings_start_it_and_a_refusal_blocks_the_call(self):
        settings = json.loads((devloop.ROOT / ".claude/settings.json").read_text(encoding="utf-8"))
        hook, = settings["hooks"]["PreToolUse"]
        self.assertEqual(set(hook["matcher"].split("|")), {"Bash", "Edit", "Write", "NotebookEdit"})
        self.assertIn("scripts/lane_guard.py", hook["hooks"][0]["command"])
        scripts = self.root / "scripts"
        scripts.mkdir()
        (scripts / "lane_guard.py").write_bytes(Path(lane_guard.__file__).read_bytes())
        for path, code in ((self.root / "README.md", 2), (self.lanes / "lane-1/README.md", 0)):
            call = {"agent_type": "workflow-subagent", "cwd": str(self.root), "tool_input": {"file_path": str(path)}}
            done = subprocess.run([sys.executable, "-B", scripts / "lane_guard.py"], input=json.dumps(call), text=True, capture_output=True)
            self.assertEqual(done.returncode, code, done.stderr)


if __name__ == "__main__":
    unittest.main()

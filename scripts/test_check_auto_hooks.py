"""新开工作树时自动把推送钩子装好。"""

import contextlib
import io
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest import mock

import lane


class AutoHooks(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.top = Path(folder.name).resolve()
        self.seed = self.top / "main"
        clean = {name: value for name, value in os.environ.items() if not name.startswith("GIT_")}
        clean |= {"GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_SYSTEM": os.devnull,
                  "GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@example.com",
                  "GIT_COMMITTER_NAME": "t", "GIT_COMMITTER_EMAIL": "t@example.com"}
        for patch in (mock.patch.dict(os.environ, clean, clear=True),
                      mock.patch.object(lane.devloop, "ROOT", self.seed),
                      mock.patch.object(lane, "target_dir", lambda root: root / "target")):
            patch.start()
            self.addCleanup(patch.stop)
        self.seed.mkdir()
        self.write("a.txt", "x\n")
        self.write("scripts/precheck.py", "# 占位\n")
        self.write(".githooks/pre-push", '#!/bin/sh\ntouch "$(git rev-parse --show-toplevel)/pushed"\n')
        (self.seed / ".githooks/pre-push").chmod(0o755)
        self.git("init", "-q", "-b", "dev")
        self.git("add", "-A")
        self.git("commit", "-q", "-m", "x")
        self.git("init", "-q", "--bare", str(self.top / "remote"))
        self.git("remote", "add", "origin", str(self.top / "remote"))

    def write(self, name, text):
        path = self.seed / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def git(self, *args, cwd=None, ok=True):
        done = subprocess.run(["git", *args], cwd=cwd or self.seed, capture_output=True, text=True,
                              encoding="utf-8", check=False)
        if ok:
            self.assertEqual(done.returncode, 0, done.stderr)
        return done

    def open(self, path):
        said = io.StringIO()
        with contextlib.redirect_stdout(said), contextlib.redirect_stderr(said):
            code = lane.main([str(path), "-b", "task/1"])
        return code, said.getvalue()

    def test_new_worktree_gets_the_push_hook(self):
        path = self.top / "task"
        code, said = self.open(path)
        self.assertEqual(code, 0, said)
        self.assertEqual(self.git("config", "--get", "core.hooksPath").stdout.strip(), ".githooks")
        pushed = self.git("push", "-q", "origin", "HEAD:refs/heads/task/1", cwd=path, ok=False)
        self.assertEqual(pushed.returncode, 0, pushed.stderr)
        self.assertTrue((path / "pushed").exists())

    def test_an_existing_hook_folder_is_left_alone(self):
        self.git("config", "core.hooksPath", "mine")
        path = self.top / "task"
        code, said = self.open(path)
        self.assertEqual(code, 0, said)
        self.assertEqual(self.git("config", "--get", "core.hooksPath").stdout.strip(), "mine")

    def test_a_repository_without_hooks_is_not_touched(self):
        self.git("rm", "-q", "-r", ".githooks")
        self.git("commit", "-q", "-m", "x")
        code, said = self.open(self.top / "task")
        self.assertEqual(code, 0, said)
        self.assertEqual(self.git("config", "--get", "core.hooksPath", ok=False).returncode, 1)

    def test_reusing_a_worktree_installs_the_hook_again(self):
        path = self.top / "task"
        self.assertEqual(self.open(path)[0], 0)
        self.git("config", "--unset", "core.hooksPath")
        code, said = self.open(path)
        self.assertEqual(code, 0, said)
        self.assertEqual(self.git("config", "--get", "core.hooksPath").stdout.strip(), ".githooks")


if __name__ == "__main__":
    unittest.main()

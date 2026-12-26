"""任务分支推送前跑快档，编译档交给 PR 的 CI；dev、master、release 分支推送前仍跑全量。"""

from pathlib import Path
import sys
import unittest
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))

import precheck  # noqa: E402


def fast_item():
    return {"name": "格式", "tier": precheck.FAST, "run": ["cargo", "fmt", "--all", "--check"]}


def compile_item():
    return {"name": "Clippy", "tier": precheck.COMPILE, "run": ["cargo", "clippy"]}


class PushHookTiers(unittest.TestCase):
    def run_hook(self, branch, items, fast_status=precheck.PASS):
        commits = ["a" * 40]
        lines = [f"refs/heads/{branch} {'b' * 40} refs/heads/{branch} {'0' * 40}"]
        results = []

        def fake_execute(picked, root):
            results.extend(item["tier"] for item, _ in picked)
            return [{"status": fast_status, "name": p[0]["name"]} for p in picked]

        with mock.patch.object(precheck, "pushed_commits", return_value=[(branch, "b" * 40, commits)]), \
                mock.patch.object(precheck.gate_status, "stable_problems", return_value=[]), \
                mock.patch.object(precheck.gate_status, "push_problems", return_value=[]), \
                mock.patch.object(precheck.commit_record, "check_commit", return_value=[]), \
                mock.patch.object(precheck.devloop, "git", return_value="crates/kiana-core/src/lib.rs\n"), \
                mock.patch.object(precheck, "needed", return_value=[(it, ["crates/kiana-core/src/lib.rs"]) for it in items]), \
                mock.patch.object(precheck, "load_receipts", return_value=[]), \
                mock.patch.object(precheck, "already_done", return_value=None), \
                mock.patch.object(precheck, "worktree_blobs", return_value={}), \
                mock.patch.object(precheck, "commit_blobs", return_value={}), \
                mock.patch.object(precheck, "execute", side_effect=fake_execute), \
                mock.patch("sys.stderr"):
            failed = precheck.hook("origin", Path("/nonexistent"), lines)
        return failed, results

    def test_task_branch_pushes_without_local_compile(self):
        for branch in ("chore/pr-ci", "fix/123", "feat/x", "docs/y"):
            with self.subTest(branch=branch):
                failed, tiers = self.run_hook(branch, [fast_item(), compile_item()])
                self.assertFalse(failed)
                self.assertEqual(tiers, [precheck.FAST])

    def test_shared_and_release_branches_still_need_local_compile(self):
        for branch in ("dev", "master", "release/v0.2"):
            with self.subTest(branch=branch):
                failed, _ = self.run_hook(branch, [fast_item(), compile_item()])
                self.assertTrue(failed)

    def test_task_branch_still_blocked_when_fast_check_fails(self):
        failed, tiers = self.run_hook("fix/123", [fast_item(), compile_item()], fast_status=precheck.FAIL)
        self.assertTrue(failed)
        self.assertEqual(tiers, [precheck.FAST])


if __name__ == "__main__":
    unittest.main()

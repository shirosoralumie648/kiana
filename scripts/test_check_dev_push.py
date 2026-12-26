"""任务分支推送前在期限内只跑快档，编译档交给 PR 的 CI；dev、master、release 分支推送前仍跑全量。"""

import contextlib
import io
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))

import precheck  # noqa: E402

GOOD_MSG = "测试提交\n\n跑过：临时仓库夹具测试\n没试：无\n"
ZERO_SHA = "0" * 40


def fast_item():
    return {"name": "格式", "tier": precheck.FAST, "run": ["cargo", "fmt", "--all", "--check"]}


def compile_item():
    return {"name": "Clippy", "tier": precheck.COMPILE, "run": ["cargo", "clippy"]}


def run_hook_mock(branch, items, fast_status=precheck.PASS, today="2026-12-26", done=None, commits=None):
    commits = commits or ["a" * 40]
    lines = [f"refs/heads/{branch} {'b' * 40} refs/heads/{branch} {ZERO_SHA}"]
    results = []

    def fake_execute(picked, root):
        results.extend(item["tier"] for item, _ in picked)
        return [{"status": fast_status, "name": p[0]["name"]} for p in picked]

    stderr = io.StringIO()
    with mock.patch.object(precheck, "pushed_commits", return_value=[(branch, "b" * 40, commits)]), \
            mock.patch.object(precheck.gate_status, "stable_problems", return_value=[]), \
            mock.patch.object(precheck.gate_status, "push_problems", return_value=[]) as push_problems, \
            mock.patch.object(precheck.commit_record, "check_commit", return_value=[]), \
            mock.patch.object(precheck.devloop, "git", return_value="crates/kiana-core/src/lib.rs\n"), \
            mock.patch.object(precheck, "needed", return_value=[(it, ["crates/kiana-core/src/lib.rs"]) for it in items]), \
            mock.patch.object(precheck, "load_receipts", return_value=[]), \
            mock.patch.object(precheck, "already_done", side_effect=lambda item, blobs, receipts: done and done(item)), \
            mock.patch.object(precheck, "worktree_blobs", return_value={}), \
            mock.patch.object(precheck, "commit_blobs", return_value={}), \
            mock.patch.object(precheck, "execute", side_effect=fake_execute), \
            contextlib.redirect_stdout(io.StringIO()), \
            contextlib.redirect_stderr(stderr):
        failed = precheck.hook("origin", Path("/nonexistent"), lines, today=today)
    return failed, results, stderr.getvalue(), push_problems


class PushHookTiers(unittest.TestCase):
    def run_hook(self, branch, items, fast_status=precheck.PASS, today="2026-12-26"):
        failed, results, _, _ = run_hook_mock(branch, items, fast_status=fast_status, today=today)
        return failed, results

    def test_task_branch_pushes_without_local_compile(self):
        for branch in ("chore/pr-ci", "fix/123", "feat/x", "docs/y"):
            with self.subTest(branch=branch):
                failed, tiers = self.run_hook(branch, [fast_item(), compile_item()], today="2026-12-26")
                self.assertFalse(failed)
                self.assertEqual(tiers, [precheck.FAST])

    def test_task_branch_compile_deferral_expires_after_deadline(self):
        self.assertEqual(precheck.DEFER_COMPILE_UNTIL, "2026-12-28")
        for today, expect_failed, expect_tiers in (
                ("2026-12-26", False, [precheck.FAST]),
                ("2026-12-28", False, [precheck.FAST]),
                ("2026-12-29", True, [precheck.FAST])):
            with self.subTest(today=today):
                failed, tiers, err, _ = run_hook_mock("fix/123", [fast_item(), compile_item()], today=today)
                self.assertEqual(failed, expect_failed)
                self.assertEqual(tiers, expect_tiers)
                if expect_failed:
                    self.assertIn("Clippy", err)

    def test_expired_deferral_still_accepts_existing_compile_receipt(self):
        failed, tiers, _, _ = run_hook_mock(
            "fix/123", [fast_item(), compile_item()], today="2026-12-29",
            done=lambda item: {"name": item["name"]} if item["tier"] == precheck.COMPILE else None)
        self.assertFalse(failed)
        self.assertEqual(tiers, [precheck.FAST])

    def test_shared_and_release_branches_still_need_local_compile(self):
        for branch in ("dev", "master", "release/v0.2"):
            with self.subTest(branch=branch):
                failed, tiers = self.run_hook(branch, [fast_item(), compile_item()], today="2026-12-26")
                self.assertTrue(failed)
                self.assertEqual(tiers, [precheck.FAST])

    def test_task_branch_still_blocked_when_fast_check_fails(self):
        failed, tiers = self.run_hook("fix/123", [fast_item(), compile_item()], fast_status=precheck.FAIL)
        self.assertTrue(failed)
        self.assertEqual(tiers, [precheck.FAST])


class PushedCommitsArgs(unittest.TestCase):
    def rev_list_args(self, branch, old):
        calls = []

        def fake_git(*args, root=None, check=True):
            calls.append(args)
            return ""

        tip = "b" * 40
        with mock.patch.object(precheck.devloop, "git", side_effect=fake_git):
            list(precheck.pushed_commits([f"refs/heads/{branch} {tip} refs/heads/{branch} {old}"], "origin", Path("/x")))
        rev_list = next(args for args in calls if args[0] == "rev-list")
        return rev_list, calls

    def test_shared_branch_does_not_exclude_other_remote_branches(self):
        for branch in ("dev", "master", "release/v0.2"):
            with self.subTest(branch=branch):
                old = "c" * 40
                args, _ = self.rev_list_args(branch, old)
                self.assertIn(f"^{old}", args)
                self.assertNotIn("--not", args)
                self.assertFalse(any(a.startswith("--remotes=") for a in args), args)

    def test_new_shared_branch_excludes_remote_dev_baseline(self):
        rev_args = []

        def fake_git(*args, root=None, check=True):
            if args[0] == "rev-parse" and "refs/remotes/origin/dev^{commit}" in args:
                return "d" * 40 + "\n"
            if args[0] == "rev-list":
                rev_args.append(args)
                return "e" * 40 + "\n"
            return ""

        with mock.patch.object(precheck.devloop, "git", side_effect=fake_git):
            out = list(precheck.pushed_commits(
                [f"refs/heads/release/v0.3 {'e' * 40} refs/heads/release/v0.3 {ZERO_SHA}"], "origin", Path("/x")))
        self.assertEqual(out, [("release/v0.3", "e" * 40, ["e" * 40])])
        self.assertIn("^refs/remotes/origin/dev", rev_args[0])
        self.assertNotIn("--not", rev_args[0])

    def test_task_branch_still_excludes_remote_branches(self):
        args, _ = self.rev_list_args("feat/x", "c" * 40)
        self.assertIn("--not", args)
        self.assertIn("--remotes=origin", args)


class RealBareRemotePush(unittest.TestCase):
    """用真实的本地 bare remote 和工作仓库复现“先推任务分支、再直推同一 SHA 到共享分支”。"""

    def setUp(self):
        folder = tempfile.TemporaryDirectory(prefix="precheck push ")
        self.addCleanup(folder.cleanup)
        self.top = Path(folder.name).resolve()
        self.remote = self.top / "remote.git"
        self.root = self.top / "work"
        clean = {name: value for name, value in os.environ.items() if not name.startswith("GIT_")}
        clean.update({
            "GIT_CONFIG_GLOBAL": os.devnull,
            "GIT_CONFIG_SYSTEM": os.devnull,
            "GIT_AUTHOR_NAME": "t",
            "GIT_AUTHOR_EMAIL": "t@example.com",
            "GIT_COMMITTER_NAME": "t",
            "GIT_COMMITTER_EMAIL": "t@example.com",
            "GIT_TERMINAL_PROMPT": "0",
        })
        self.env = clean
        self.git("init", "-q", "--bare", str(self.remote), cwd=self.top)
        self.git("init", "-q", "-b", "dev", str(self.root), cwd=self.top)
        self.git("remote", "add", "origin", str(self.remote), cwd=self.root)
        # commit_record 只检查包含 scripts/commit_record.py 的提交；放个占位文件让提交说明检查真的生效。
        self.write("scripts/commit_record.py", "# 夹具占位：让 commit_record 检查这些提交。\n")
        # 造 60 个历史提交：新建共享分支若误把全仓历史当新增，列表里就会多出这 60 个提交。
        self.history = []
        for index in range(60):
            self.write("history.txt", f"history {index}\n")
            self.commit(f"历史 {index}\n\n跑过：夹具\n没试：无\n")
            self.history.append(self.rev("HEAD"))
        self.write("crates/kiana-core/src/lib.rs", "pub fn base() {}\n")
        self.dev_old = self.commit(GOOD_MSG)
        self.git("push", "-q", "--no-verify", "origin", "dev", cwd=self.root)
        self.git("push", "-q", "--no-verify", "origin", f"{self.dev_old}:refs/heads/release/v0.2", cwd=self.root)

    def git(self, *args, cwd=None):
        done = subprocess.run(["git", *args], cwd=cwd or self.root, env=self.env, capture_output=True,
                              encoding="utf-8", check=False)
        self.assertEqual(done.returncode, 0, f"git {args} failed: {done.stderr}")
        return done.stdout

    def write(self, name, text):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def commit(self, message=GOOD_MSG):
        self.git("add", "-A")
        self.git("commit", "-q", "--no-verify", "--allow-empty", "-m", message)
        return self.rev("HEAD")

    def rev(self, ref):
        return self.git("rev-parse", ref).strip()

    def hook_with_fake_checks(self, line, today="2026-12-26", needed=None):
        executed, pushed_calls = [], []

        def fake_execute(picked, root):
            executed.extend(item["tier"] for item, _ in picked)
            return [{"status": precheck.PASS, "name": item["name"]} for item, _ in picked]

        checks = needed or (lambda names, root: [
            (fast_item(), ["crates/kiana-core/src/lib.rs"]),
            (compile_item(), ["crates/kiana-core/src/lib.rs"]),
        ])
        stderr = io.StringIO()
        with mock.patch.object(precheck.gate_status, "stable_problems", return_value=[]), \
                mock.patch.object(precheck.gate_status, "push_problems", side_effect=lambda *a: pushed_calls.append(a) or []), \
                mock.patch.object(precheck, "needed", side_effect=checks), \
                mock.patch.object(precheck, "load_receipts", return_value=[]), \
                mock.patch.object(precheck, "already_done", return_value=None), \
                mock.patch.object(precheck, "worktree_blobs", return_value={}), \
                mock.patch.object(precheck, "commit_blobs", return_value={}), \
                mock.patch.object(precheck, "execute", side_effect=fake_execute), \
                contextlib.redirect_stderr(stderr), contextlib.redirect_stdout(io.StringIO()):
            failed = precheck.hook("origin", self.root, [line], today=today)
        return failed, executed, pushed_calls, stderr.getvalue()

    def drop_remote_shared_refs(self):
        """让远端和本地追踪引用都不存在任何共享分支（dev、master、release/*）。"""
        for name in (precheck.devloop.DEV, precheck.devloop.STABLE, "release/v0.2"):
            self.git("update-ref", "-d", f"refs/heads/{name}", cwd=self.remote)
            self.git("update-ref", "-d", f"refs/remotes/origin/{name}")

    def make_task_commit_already_on_origin(self):
        self.git("checkout", "-q", "-b", "feat/x")
        self.write("crates/kiana-core/src/lib.rs", "pub fn changed() {}\n")
        tip = self.commit()
        self.git("push", "-q", "--no-verify", "origin", "feat/x")
        # 确认前提成立：提交已经在远端任务分支上，旧写法 --not --remotes=origin 会把它过滤掉。
        self.assertEqual(self.rev("refs/remotes/origin/feat/x"), tip)
        return tip

    def test_commit_already_on_task_branch_cannot_bypass_dev_compile_check(self):
        tip = self.make_task_commit_already_on_origin()
        line = f"refs/heads/dev {tip} refs/heads/dev {self.dev_old}"

        pushed = list(precheck.pushed_commits([line], "origin", self.root))
        self.assertEqual(pushed, [("dev", tip, [tip])])

        failed, executed, pushed_calls, err = self.hook_with_fake_checks(line, today="2026-12-26")
        self.assertTrue(failed, "直推 dev 不能因提交已推到 feat/x 而跳过编译档")
        self.assertIn("Clippy", err)
        self.assertEqual(executed, [precheck.FAST], "编译档缺失时只先跑快档，不在这里编译")
        self.assertEqual(pushed_calls, [("dev", [tip], self.root)], "直推 dev 还要跑 gate_status.push_problems")

    def test_commit_already_on_task_branch_cannot_bypass_release_compile_check(self):
        tip = self.make_task_commit_already_on_origin()
        line = f"refs/heads/release/v0.2 {tip} refs/heads/release/v0.2 {self.dev_old}"
        pushed = list(precheck.pushed_commits([line], "origin", self.root))
        self.assertEqual(pushed, [("release/v0.2", tip, [tip])])
        failed, _, _, err = self.hook_with_fake_checks(line, today="2026-12-26")
        self.assertTrue(failed)
        self.assertIn("Clippy", err)

    def test_task_branch_push_still_defers_compile_before_deadline_and_not_after(self):
        self.make_task_commit_already_on_origin()
        # 在 feat/x 上继续推一个新提交（尚未出现在任何远端分支上），走任务分支原有逻辑。
        old_tip = self.rev("origin/feat/x")
        self.write("crates/kiana-core/src/lib.rs", "pub fn next_change() {}\n")
        tip = self.commit()
        line = f"refs/heads/feat/x {tip} refs/heads/feat/x {old_tip}"
        failed, executed, _, _ = self.hook_with_fake_checks(line, today="2026-12-26")
        self.assertFalse(failed)
        self.assertEqual(executed, [precheck.FAST])
        failed, executed, _, err = self.hook_with_fake_checks(line, today="2026-12-29")
        self.assertTrue(failed)
        self.assertIn("Clippy", err)

    def test_new_release_branch_lists_only_commits_after_baseline(self):
        self.git("checkout", "-q", "-b", "release/v0.3", self.dev_old)
        self.write("crates/kiana-core/src/lib.rs", "pub fn release_fix() {}\n")
        n1 = self.commit()
        self.write("notes.txt", "release notes\n")
        n2 = self.commit()
        # 不推送这条新分支，按 pre-push 新建分支（old 全零）的输入检查。
        line = f"refs/heads/release/v0.3 {n2} refs/heads/release/v0.3 {ZERO_SHA}"
        pushed = list(precheck.pushed_commits([line], "origin", self.root))
        self.assertEqual(pushed, [("release/v0.3", n2, [n1, n2])])
        self.assertTrue(set(self.history).isdisjoint(pushed[0][2]))

        failed, _, _, err = self.hook_with_fake_checks(line, today="2026-12-26")
        self.assertTrue(failed)
        self.assertIn("Clippy", err)

        # 即使新分支 tip 已经在远端任务分支上，新建 release 分支也不该把它漏掉。
        self.git("push", "-q", "--no-verify", "origin", f"{n2}:refs/heads/feat/elsewhere")
        pushed = list(precheck.pushed_commits([line], "origin", self.root))
        self.assertEqual(pushed[0][2], [n1, n2])

    def test_new_shared_branch_without_remote_shared_refs_does_not_use_local_branch_as_base(self):
        # 远端没有任何共享分支引用时，本地 dev 不能当排除基准，历史提交都要进入校验。
        self.drop_remote_shared_refs()
        self.git("checkout", "-q", "-b", "release/v0.4", self.dev_old)
        n1 = self.commit()
        line = f"refs/heads/release/v0.4 {n1} refs/heads/release/v0.4 {ZERO_SHA}"
        self.assertIsNone(precheck._shared_base("origin", "release/v0.4", self.root))
        pushed = list(precheck.pushed_commits([line], "origin", self.root))
        self.assertEqual(pushed[0][2][-1], n1)
        self.assertIn(self.dev_old, pushed[0][2], "没有远端共享基准时，本地分支不能把已提交历史排除掉")

    def test_new_dev_checks_unpushed_local_master_commit(self):
        # 远端没有共享分支引用：本地 master 上未推送的 Rust 提交 A 不能被当成 dev 的排除基准，
        # 只改 notes 的子提交 B 推 dev 时必须连 A 一起检查，缺编译档要拦下。
        self.drop_remote_shared_refs()
        self.write("crates/kiana-core/src/lib.rs", "pub fn unpushed_rust() {}\n")
        rust = self.commit()
        self.git("branch", "-f", "master", rust)
        self.write("notes.txt", "notes only\n")
        notes = self.commit()
        self.assertEqual(self.rev("refs/heads/master"), rust)
        self.assertEqual(self.rev("refs/heads/dev"), notes)
        line = f"refs/heads/dev {notes} refs/heads/dev {ZERO_SHA}"

        self.assertIsNone(precheck._shared_base("origin", "dev", self.root))
        pushed = list(precheck.pushed_commits([line], "origin", self.root))
        self.assertEqual(pushed[0][2][-1], notes)
        self.assertIn(rust, pushed[0][2], "本地 master 上的未推送提交 A 不能因本地分支被当成基准而漏查")
        self.assertIn(self.history[0], pushed[0][2])

        def needed(names, root):
            if any(name.startswith("crates/") for name in names):
                return [(fast_item(), ["crates/kiana-core/src/lib.rs"]),
                        (compile_item(), ["crates/kiana-core/src/lib.rs"])]
            return []

        failed, executed, pushed_calls, err = self.hook_with_fake_checks(line, today="2026-12-26", needed=needed)
        self.assertTrue(failed, "新建 dev 时 A 的 Rust 改动必须进入检查，缺编译档应拦下")
        self.assertIn("Clippy", err)
        self.assertEqual(executed, [precheck.FAST])
        self.assertEqual(pushed_calls, [("dev", pushed[0][2], self.root)])

    def test_new_dev_from_remote_task_branch_tip_still_requires_compile(self):
        # 远端 dev 不存在，同一 tip 已经推到远端任务分支 feat/x，新建 dev 时仍要查编译档。
        self.drop_remote_shared_refs()
        tip = self.make_task_commit_already_on_origin()
        line = f"refs/heads/dev {tip} refs/heads/dev {ZERO_SHA}"

        self.assertIsNone(precheck._shared_base("origin", "dev", self.root))
        pushed = list(precheck.pushed_commits([line], "origin", self.root))
        self.assertEqual(pushed[0][2][-1], tip)
        self.assertIn(self.history[0], pushed[0][2], "远端任务分支引用不能当新建共享分支的排除基准")

        failed, executed, pushed_calls, err = self.hook_with_fake_checks(line, today="2026-12-26")
        self.assertTrue(failed, "已推到远端任务分支的提交提升到 dev 时仍要求编译档")
        self.assertIn("Clippy", err)
        self.assertEqual(executed, [precheck.FAST])
        self.assertEqual(pushed_calls, [("dev", pushed[0][2], self.root)])

    def test_new_shared_branch_never_excludes_itself_via_local_branch_ref(self):
        # origin 上还没有 dev（refs/remotes/origin/dev 不存在），本地当前分支恰好是 dev 且 refs/heads/dev == tip。
        self.drop_remote_shared_refs()
        self.git("checkout", "-q", "dev")
        self.write("notes.txt", "brand new dev\n")
        tip = self.commit()
        self.assertEqual(self.rev("refs/heads/dev"), tip)
        line = f"refs/heads/dev {tip} refs/heads/dev {ZERO_SHA}"
        pushed = list(precheck.pushed_commits([line], "origin", self.root))
        self.assertEqual(len(pushed), 1)
        self.assertEqual(pushed[0][2][-1], tip, "新建 dev 且本地 dev 指向 tip 时，绝不能把 refs/heads/dev 当作排除基准")

    def test_new_shared_branch_does_not_use_a_base_ref_that_already_contains_tip(self):
        # 本地 dev 已经包含被推送的新分支 tip 时，也不能用 ^dev 把 tip 排除掉。
        self.git("update-ref", "-d", "refs/remotes/origin/dev")
        self.git("checkout", "-q", "-b", "release/v0.5", self.dev_old)
        self.git("branch", "-f", "dev", self.dev_old)
        n1 = self.commit()
        self.git("branch", "-f", "dev", n1)  # 本地 dev 已包含 n1
        line = f"refs/heads/release/v0.5 {n1} refs/heads/release/v0.5 {ZERO_SHA}"
        pushed = list(precheck.pushed_commits([line], "origin", self.root))
        self.assertEqual(pushed[0][2][0], n1)

    def test_new_release_at_origin_dev_tip_does_not_recheck_history(self):
        # 已发布到 dev 的旧提交可能没有验证记录；新建 release 分支指向同一 tip 时不应把它当新提交。
        self.write("history.txt", "published without record\n")
        published = self.commit("旧的已发布提交\n")
        self.git("push", "-q", "--no-verify", "origin", "dev")
        self.git("push", "-q", "--no-verify", "origin", f"{published}:refs/heads/release/v0.2")
        self.assertTrue(precheck.commit_record.check_commit(published, self.root),
                        "前提：这个已发布提交缺少验证记录，被当成新提交就会拦下推送")
        self.git("checkout", "-q", "-b", "release/v0.9")
        line = f"refs/heads/release/v0.9 {published} refs/heads/release/v0.9 {ZERO_SHA}"

        pushed = list(precheck.pushed_commits([line], "origin", self.root))
        self.assertEqual(pushed, [("release/v0.9", published, [])])

        failed, executed, pushed_calls, err = self.hook_with_fake_checks(line, today="2026-12-26")
        self.assertFalse(failed, err)
        self.assertEqual(executed, [])
        self.assertEqual(pushed_calls, [])

    def test_new_release_at_commit_already_in_origin_dev_does_not_recheck_history(self):
        # 新建 release 分支指向的提交已被远端共享分支包含时，同样没有新提交要查。
        self.write("history.txt", "published without record\n")
        published = self.commit("旧的已发布提交\n")
        self.git("push", "-q", "--no-verify", "origin", "dev")
        self.git("push", "-q", "--no-verify", "origin", f"{published}:refs/heads/release/v0.2")
        self.git("checkout", "-q", "-b", "release/v0.8", self.dev_old)
        line = f"refs/heads/release/v0.8 {self.dev_old} refs/heads/release/v0.8 {ZERO_SHA}"

        pushed = list(precheck.pushed_commits([line], "origin", self.root))
        self.assertEqual(pushed, [("release/v0.8", self.dev_old, [])])

        failed, executed, pushed_calls, err = self.hook_with_fake_checks(line, today="2026-12-26")
        self.assertFalse(failed, err)
        self.assertEqual(executed, [])
        self.assertEqual(pushed_calls, [])

    def test_new_release_ahead_of_dev_checks_only_new_commits(self):
        # dev 上已发布但缺验证记录的旧提交不应被重查；release 领先 dev 的部分只查新提交。
        self.write("history.txt", "published without record\n")
        published = self.commit("旧的已发布提交\n")
        self.git("push", "-q", "--no-verify", "origin", "dev")
        self.git("checkout", "-q", "-b", "release/v1.0")
        self.write("crates/kiana-core/src/lib.rs", "pub fn release() {}\n")
        new = self.commit()
        line = f"refs/heads/release/v1.0 {new} refs/heads/release/v1.0 {ZERO_SHA}"

        pushed = list(precheck.pushed_commits([line], "origin", self.root))
        self.assertEqual(pushed, [("release/v1.0", new, [new])])

        failed, executed, _, err = self.hook_with_fake_checks(line, today="2026-12-26")
        self.assertTrue(failed, "共享分支缺少编译档自查应拦下")
        self.assertIn("Clippy", err)
        self.assertNotIn(published[:8], err, "已发布历史提交不应被当成新提交检查")
        self.assertEqual(executed, [precheck.FAST])

    def test_remote_task_branch_pointing_at_or_containing_tip_is_not_a_baseline(self):
        # 没有可用的共享基准时，远端任务分支即使等于或包含 tip 也不能拿来排除提交。
        self.git("checkout", "-q", "-b", "feat/contains-tip", self.dev_old)
        self.write("crates/kiana-core/src/lib.rs", "pub fn task() {}\n")
        tip = self.commit()
        self.git("push", "-q", "--no-verify", "origin", "feat/contains-tip")
        self.git("update-ref", "-d", "refs/remotes/origin/dev")
        self.git("update-ref", "-d", "refs/remotes/origin/release/v0.2")
        self.git("branch", "-f", "dev", tip)
        line = f"refs/heads/release/v0.6 {tip} refs/heads/release/v0.6 {ZERO_SHA}"

        self.assertIsNone(precheck._shared_base("origin", "release/v0.6", self.root))
        pushed = list(precheck.pushed_commits([line], "origin", self.root))
        self.assertEqual(pushed[0][2][-1], tip)
        self.assertIn(self.history[0], pushed[0][2], "任务分支等于 tip 时不能当基准把历史排除")

        # 远端任务分支再前进一步，严格包含 tip。
        self.write("notes.txt", "task ahead\n")
        ahead = self.commit()
        self.git("push", "-q", "--no-verify", "origin", "feat/contains-tip")
        self.assertEqual(self.rev("refs/remotes/origin/feat/contains-tip"), ahead)
        self.assertIsNone(precheck._shared_base("origin", "release/v0.6", self.root))
        pushed = list(precheck.pushed_commits([line], "origin", self.root))
        self.assertIn(self.history[0], pushed[0][2], "任务分支包含 tip 时不能当基准把历史排除")


if __name__ == "__main__":
    unittest.main()

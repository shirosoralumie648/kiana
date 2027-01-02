"""gate_status 收集重试才过的测试，以及复盘里 3 天阈值提示。"""

from datetime import datetime, timedelta, timezone
from http.client import IncompleteRead
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest import mock

import daily_review
import devloop
import gate_status


def flaky(name):
    return f"2026-12-22T01:00:00.0000000Z    FLAKY 2/3 [  12.4s] ( 4/99) {name}\n"


class BatchStatus(unittest.TestCase):
    NOW = datetime(2026, 12, 30, tzinfo=timezone.utc)
    PR = dict(number=845, head=dict(ref="batch/a", sha="b" * 40), created_at="2026-12-28T00:00:00Z")
    TIP = dict(object=dict(sha="a" * 40))

    def test_independent_strict_thresholds(self):
        for files, elapsed, yellow in [(10, 0, False), (11, 0, True), (0, 1, True)]:
            with self.subTest(files=files, elapsed=elapsed), \
                    mock.patch.object(gate_status, "api", side_effect=[[self.PR], self.TIP]), \
                    mock.patch.object(gate_status, "conflict_count", return_value=files) as count:
                line = gate_status.batch_status(self.NOW + timedelta(seconds=elapsed))
                count.assert_called_once_with("a" * 40, "b" * 40, deadline=mock.ANY)
                self.assertEqual("黄灯" in line, yellow)
                self.assertIn(f"#845 冲突 {files} 个文件", line)

    def test_multiple_batches_and_partial_results(self):
        older = self.PR | dict(number=801, created_at="2026-12-26T22:00:00Z")
        with mock.patch.object(gate_status, "api", side_effect=[[self.PR, older], self.TIP]), \
                mock.patch.object(gate_status, "conflict_count", side_effect=[4, None]):
            line = gate_status.batch_status(self.NOW)
        for part in ("黄灯", "3 天 2 小时", "#845 冲突 4 个文件", "#801 冲突 未知"):
            self.assertIn(part, line)

    def test_local_merges_share_one_deadline(self):
        pulls = [self.PR, self.PR | dict(number=900)]
        with mock.patch.object(gate_status, "api", side_effect=[pulls, self.TIP]), \
                mock.patch.object(gate_status, "monotonic", side_effect=[10, 11, 15]), \
                mock.patch.object(gate_status, "conflict_count", return_value=12) as count:
            line = gate_status.batch_status(self.NOW)
        count.assert_called_once_with("a" * 40, "b" * 40, deadline=15)
        self.assertIn("#845 冲突 12 个文件", line)
        self.assertIn("#900 冲突 未知", line)
        self.assertIn("黄灯", line)

    def test_no_open_batch_and_offline_are_distinct(self):
        for reply, expected in [(None, "未知"), ([], "暂无"), ([dict(head=dict(ref="fix/a"))], "暂无")]:
            with mock.patch.object(gate_status, "api", return_value=reply) as api:
                self.assertIn(expected, gate_status.batch_status())
                self.assertEqual(api.call_count, 1)
        with mock.patch.object(gate_status, "api", side_effect=[[self.PR], None]):
            self.assertIn("#845 冲突 未知", gate_status.batch_status(self.NOW))

    def test_ambiguous_gh_write_is_not_replayed(self):
        with mock.patch.object(gate_status, "slug", return_value="example/kiana"), \
                mock.patch("shutil.which", return_value="gh"), mock.patch("urllib.request.urlopen") as urlopen, \
                mock.patch("subprocess.run", side_effect=subprocess.TimeoutExpired("gh", 30)):
            urlopen.return_value.__enter__.return_value.read.return_value = b"null"
            for method in ("POST", "PATCH"):
                self.assertIsNone(gate_status.api("issues", method, {"body": "test"}))
            urlopen.assert_not_called()

    def test_truncated_batch_response_does_not_change_exit_code(self):
        state = dict(state="绿", sha="a" * 40, running=[])
        with mock.patch.object(gate_status, "read", return_value=state), \
                mock.patch.object(gate_status, "slug", return_value="example/kiana"), \
                mock.patch("shutil.which", return_value=None), mock.patch("urllib.request.urlopen") as urlopen, \
                mock.patch("sys.argv", ["gate_status.py"]), mock.patch("builtins.print") as output:
            urlopen.return_value.__enter__.return_value.read.side_effect = IncompleteRead(b"[")
            self.assertEqual(gate_status.main(), 0)
            self.assertIn("批次：未知", output.call_args.args[0])

    def test_advisory_only_in_human_output(self):
        state = dict(state="绿", sha="a" * 40, running=[])
        with mock.patch.object(gate_status, "read", return_value=state), \
                mock.patch.object(gate_status, "batch_status", return_value="批次（黄灯）") as status, \
                mock.patch("builtins.print") as output:
            with mock.patch("sys.argv", ["gate_status.py", "--json"]):
                self.assertEqual(gate_status.main(), 0)
                status.assert_not_called()
            with mock.patch("sys.argv", ["gate_status.py"]):
                self.assertEqual(gate_status.main(), 0)
                output.assert_called_with("批次（黄灯）")

    def test_real_merge_counts_files_and_leaves_dirty_source_untouched(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
            env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")

            def git(*args):
                return subprocess.check_output(["git", *args], cwd=root, env=env).decode().strip()

            def commit(text):
                for name in ("a", "two words"):
                    (root / name).write_text(text)
                git("add", ".")
                git("-c", "user.name=test", "-c", "user.email=test@localhost", "commit", "-qm", text)
                return git("rev-parse", "HEAD")

            git("init", "--template=", "-q")
            base = commit("base")
            tip = commit("next")
            git("checkout", "-q", "--detach", base)
            batch = commit("batch")
            (root / "a").write_text("dirty")
            with mock.patch.dict(os.environ, env, clear=True):
                self.assertEqual(gate_status.conflict_count(tip, batch, root), 2)
                self.assertEqual(gate_status.conflict_count(base, batch, root), 0)
                self.assertIsNone(gate_status.conflict_count(tip, "f" * 40, root))
            self.assertEqual(git("rev-parse", "HEAD"), batch)
            self.assertEqual(git("status", "--porcelain"), "M a")
            self.assertEqual((root / "a").read_text(), "dirty")


class BatchPlan(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        self.env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
        self.git("init", "-q", "--template=")
        self.base = self.commit("base")

    def git(self, *args):
        return subprocess.check_output(
            ["git", "-c", "user.name=test", "-c", "user.email=test@localhost", *args],
            cwd=self.root,
            env=self.env,
            text=True,
        ).strip()

    def commit(self, text):
        (self.root / "file").write_text(text)
        self.git("add", "file")
        self.git("commit", "-qm", text)
        return self.git("rev-parse", "HEAD")

    def plan(self, tip, batches=(), base=None):
        replies = {"git/ref/heads/dev": base or self.base, "git/ref/heads/next": tip}

        def api(path, **kwargs):
            if path.startswith("pulls?state=open&base=dev&"):
                return list(batches)
            return {"object": {"sha": replies[path]}}

        with mock.patch.object(gate_status, "api", side_effect=api):
            return gate_status.batch_plan(self.root)

    def test_cut_by_landing_order_not_number_or_number_of_side_commits(self):
        self.git("checkout", "-qb", "task")
        self.commit("part 1")
        self.commit("part 2")
        self.git("checkout", "-q", "--detach", self.base)
        self.git("merge", "--no-ff", "-qm", "Merge pull request #21 from topic", "task")
        for number in range(20, 12, -1):
            tip = self.commit(f"Merge pull request #{number} from topic")
        self.assertEqual(self.plan(tip)[0], 0)
        cutoff = self.commit("direct change")
        self.assertEqual(self.plan(cutoff)[0], 1)
        head = self.commit("Merge pull request #12 from topic")
        (self.root / "file").write_text("local change")
        code, line = self.plan(head)
        self.assertEqual(code, 1)
        self.assertIn("11 条", line)
        self.assertIn("#21 #20", line)
        self.assertIn(cutoff, line)
        self.assertNotIn("#12", line)
        self.assertEqual(self.git("rev-parse", "HEAD"), head)
        self.assertEqual((self.root / "file").read_text(), "local change")

    def test_open_batch_freezes_dispatch_and_excludes_its_history(self):
        batch = self.commit("Merge pull request #21 from first")
        pr = dict(number=88, head=dict(ref="batch/example", sha=batch))
        head = self.commit("Merge pull request #22 from second")
        code, line = self.plan(head, [pr])
        self.assertEqual(code, 1)
        for part in ("#88", "暂停普通派工", "只预览", "#22"):
            self.assertIn(part, line)
        self.assertNotIn("#21", line)
        self.assertEqual(self.plan(batch, [pr])[0], 1)
        self.assertEqual(self.plan(head, [pr, pr])[0], 2)

    def test_missing_history_is_not_an_empty_queue(self):
        self.assertEqual(self.plan(self.base)[0], 0)
        self.assertEqual(self.plan("a" * 40)[0], 2)
        self.assertEqual(self.plan("--all")[0], 2)
        self.assertEqual(self.plan(self.base, base=self.commit("ahead"))[0], 1)
        self.assertEqual(self.plan(self.base, [BatchStatus.PR] * 100)[0], 2)
        self.assertEqual(self.plan(self.base, [dict(head=dict(ref=None))])[0], 2)
        with mock.patch.object(gate_status, "api", return_value=None):
            self.assertEqual(gate_status.batch_plan(self.root)[0], 2)

    def test_bad_pr_metadata_never_allows_dispatch(self):
        valid = dict(head=dict(ref="batch/example", sha=self.base))
        for pr in [
            dict(head=dict(ref="")),
            valid | dict(number=None),
            valid | dict(number=True),
            valid | dict(number=0),
        ]:
            with self.subTest(pr=pr):
                self.assertEqual(self.plan(self.base, [pr])[0], 2)

    def test_skip_empty_ten_and_count_the_remainder(self):
        for _ in range(5):
            self.commit("temporary change")
            empty = self.commit("base")
        first = self.commit("feature 1")
        code, line = self.plan(first)
        self.assertEqual(code, 0)
        self.assertIn("待核对 1 条", line)
        self.assertIn(first, line)
        self.assertNotIn(empty, line)
        for n in range(2, 11):
            tenth = self.commit(f"feature {n}")
        code, line = self.plan(tenth)
        self.assertEqual(code, 1)
        self.assertIn("待核对 10 条", line)
        self.assertIn(tenth, line)

    def test_skip_backports_only_if_the_trial_merge_matches_dev(self):
        self.git("checkout", "-qb", "dev")
        self.commit("repair 10")
        (self.root / "only-dev").write_text("preserve this")
        self.git("add", "only-dev")
        self.git("commit", "-qm", "dev only")
        dev = self.git("rev-parse", "HEAD")
        self.git("checkout", "-qb", "next", self.base)
        for n in range(1, 11):
            cutoff = self.commit(f"repair {n}")
        self.commit("feature")
        self.git("merge", "--no-ff", "-qm", "sync dev", "dev", "-Xours")
        tip = self.git("rev-parse", "HEAD")
        code, line = self.plan(tip, base=dev)
        self.assertEqual(code, 0)
        self.assertIn("待核对 2 条", line)
        self.assertIn(tip, line)
        self.assertNotIn(cutoff, line)

    def test_conflicting_cutoff_keeps_its_place(self):
        self.git("checkout", "-qb", "dev")
        dev = self.commit("dev fix")
        self.git("checkout", "-qb", "next", self.base)
        for n in range(10):
            cutoff = self.commit(f"next {n}")
        self.git("merge", "--no-ff", "-qm", "sync dev", "dev", "-Xours")
        code, line = self.plan(self.git("rev-parse", "HEAD"), base=dev)
        self.assertEqual(code, 1)
        self.assertIn("冲突 1 个文件", line)
        self.assertIn(cutoff, line)

    def test_identical_sync_closes_a_conflicting_prefix_but_not_a_later_batch(self):
        self.git("checkout", "-qb", "dev")
        dev = self.commit("delivered")
        self.git("checkout", "-qb", "next", self.base)
        for number in range(10):
            old = self.commit(f"old edit {number}")
        self.commit("delivered")
        self.git("merge", "--no-ff", "-qm", "sync", "dev")
        for number in range(9):
            ninth = self.commit(f"Merge pull request #{number + 70} from feature")
        code, line = self.plan(ninth, base=dev)
        self.assertEqual(code, 0, line)
        self.assertIn("待核对 9 条", line)
        self.assertIn("#70", line)
        self.assertNotIn(old, line)
        tenth = self.commit("new cutoff")
        eleventh = self.commit("beyond cutoff")
        for tip, count in ((tenth, 10), (eleventh, 11)):
            code, line = self.plan(tip, base=dev)
            self.assertEqual(code, 1, line)
            self.assertIn(f"待核对 {count} 条", line)
            self.assertIn(f"截止 {tenth}", line)
            self.assertEqual(line.splitlines()[-1].split(), [f"#{n}" for n in range(70, 79)] + [tenth[:9]])
        active = dict(number=88, head=dict(ref="batch/example", sha=dev))
        code, line = self.plan(eleventh, [active])
        self.assertEqual(code, 1)
        self.assertIn("#88", line)
        self.assertIn(old, line)

    def test_sync_that_discards_a_next_change_still_reports_the_original_conflict(self):
        self.git("checkout", "-qb", "dev")
        dev = self.commit("dev fix")
        self.git("checkout", "-qb", "next", self.base)
        for number in range(10):
            old = self.commit(f"pending {number}")
        self.git("merge", "--no-ff", "-qm", "sync", "dev", "-Xtheirs")
        code, line = self.plan(self.commit("new feature"), base=dev)
        self.assertEqual(code, 1, line)
        self.assertIn(old, line)
        self.assertIn("冲突 1 个文件", line)

    def test_missing_promised_object_is_not_fetched(self):
        with tempfile.TemporaryDirectory() as remote:
            self.git("clone", "-q", "--no-local", ".", remote)
            self.git("-C", remote, "commit", "--allow-empty", "-qm", "new")
            tip = self.git("-C", remote, "rev-parse", "HEAD")
            self.git("-C", remote, "config", "uploadpack.allowFilter", "true")
            self.git("remote", "add", "origin", Path(remote).resolve().as_uri())
            self.git("config", "remote.origin.promisor", "true")
            packs = self.root / ".git" / "objects" / "pack"
            before = set(packs.iterdir())
            with mock.patch.dict(os.environ, self.env, clear=True):
                code, _ = self.plan(tip)
            self.assertEqual(set(packs.iterdir()), before)
            self.assertEqual(code, 2)

    def test_already_delivered_history_and_empty_sync_are_not_a_new_batch(self):
        self.git("checkout", "-qb", "next")
        self.commit("Merge pull request #9 from topic")
        self.git("checkout", "-qb", "dev", self.base)
        self.git("merge", "--no-ff", "-qm", "Merge batch", "next")
        dev = self.git("rev-parse", "HEAD")
        self.git("checkout", "-q", "next")
        self.git("merge", "--no-ff", "-qm", "Merge dev", "dev")
        code, line = self.plan(self.git("rev-parse", "HEAD"), base=dev)
        self.assertEqual(code, 0)
        self.assertNotIn("截止", line)
        later = self.commit("Merge pull request #10 from later")
        code, line = self.plan(later, base=dev)
        self.assertEqual(code, 0)
        self.assertNotIn("#9", line)
        self.assertIn("#10", line)

    def test_preview_never_claims_or_reports(self):
        with mock.patch.object(gate_status, "api") as api, mock.patch("sys.stderr"):
            for extra in (["--claim", "writer"], ["--report"], ["--json"], ["--branch", "master"]):
                with (
                    mock.patch("sys.argv", ["gate_status.py", "--batch-plan", *extra]),
                    self.assertRaises(SystemExit) as result,
                ):
                    gate_status.main()
                self.assertEqual(result.exception.code, 2)
            api.assert_not_called()


class RetryJobs(unittest.TestCase):
    """绿色任务里重试才过的测试，只有跑 nextest 带重试的任务才去读日志。"""

    JOBS = [
        dict(id=1, name="verify-tests (3)", conclusion="success", steps=[]),
        dict(id=2, name="test-windows", conclusion="success", steps=[]),
        dict(id=3, name="verify-seatbelt-macos", conclusion="success", steps=[]),
        dict(id=4, name="sdk-real-binary", conclusion="success", steps=[]),
        dict(id=5, name="desktop", conclusion="success", steps=[]),
        dict(id=6, name="supply-chain-audit", conclusion="success", steps=[]),
    ]
    FLAKY = {
        1: "kiana-ai::streaming_json linear_time",
        2: "kiana-tools::windows_probe path_handling",
        3: "kiana-sandbox::seatbelt_live seatbelt_denies_write",
        4: "kiana-coding-agent::sdk_real_binary_e2e speaks_protocol",
        5: "kiana-tui::desktop desktop_launch",
        6: "kiana-tools::supply_chain audit_versions",
    }

    def test_green_retry_jobs_collect_flaky_tests(self):
        read = []

        def api(path, method="GET", data=None, raw=False):
            if "/jobs?" in path:
                return {"jobs": self.JOBS}
            if path.endswith("/logs"):
                job_id = int(path.split("/")[2])
                read.append(job_id)
                return flaky(self.FLAKY[job_id])
            raise AssertionError(path)

        retried = set()
        with mock.patch.object(gate_status, "api", api):
            found = gate_status.failed_jobs(123, retried)

        self.assertEqual(found, [])
        self.assertEqual(retried, {self.FLAKY[i] for i in (1, 2, 3, 4)})
        self.assertEqual(read, [1, 2, 3, 4])
        self.assertNotIn(5, read)
        self.assertNotIn(6, read)

    def test_the_job_that_joins_the_parts_is_not_a_problem_of_its_own(self):
        workflow = (Path(__file__).resolve().parents[1] / ".github/workflows/gate-check.yml").read_text(encoding="utf-8")
        verify = workflow.split("\n  verify:\n")[1].split("\n  check-windows:\n")[0]
        self.assertIn(f"    needs: [changes, {', '.join(gate_status.JOINED_JOBS)}]\n", verify)
        self.assertTrue(verify.split("    steps:\n", 1)[1].startswith(f"      - name: {gate_status.JOIN_STEP}\n"))
        part = dict(id=1, name="verify-tests (2)", conclusion="cancelled", steps=[])
        join = dict(id=2, name="verify", conclusion="failure", steps=[dict(name=gate_status.JOIN_STEP, conclusion="failure")])
        merge = dict(join, steps=[dict(name="Join the test reports", conclusion="failure")])
        broken = dict(part, conclusion="failure", steps=[dict(name="Workspace tests", conclusion="failure")])
        for jobs, state, names in (([part, join], "未知", []), ([broken, join], "红", ["verify-tests (2)"]),
                                   ([merge], "红", ["verify"])):
            run = dict(id=7, conclusion="failure", status="completed", head_sha="c" * 40, created_at="", html_url="")

            def api(path, method="GET", data=None, raw=False):
                return {"workflow_runs": [run]} if "/workflows/" in path else {"jobs": jobs} if "/jobs?" in path else ""

            with self.subTest(names=names), mock.patch.object(gate_status, "api", api):
                found = gate_status.read_workflow("dev", "gate-check.yml")
                self.assertEqual((found["state"], [job["job"] for job in found.get("jobs", [])]), (state, names))


class RetriedThreshold(unittest.TestCase):
    def facts(self, retried):
        return dict(branch="dev", start="2026-12-22T00:00", commits=[], runs=[], rework=[], rework_unread=0,
                    failures=[], retried=retried, promote=[], relapsed=[], reopened=[], expired=[], stale=[],
                    ablation=[])

    def test_retried_test_seen_three_days_is_marked_must_fix(self):
        three = dict(name="kiana-ai::streaming_json linear_time", runs=3, first="aaaaaaaa", tests=[],
                     days=[f"2026-12-{20 + i:02d}" for i in range(devloop.PROMOTE_AFTER_DAYS)])
        two = dict(name="kiana-tools::windows_probe path_handling", runs=2, first="bbbbbbbb", tests=[],
                   days=["2026-12-21", "2026-12-22"])
        text = daily_review.summary(self.facts([three, two]))

        def line(word):
            return next(row for row in text.splitlines() if word in row)

        self.assertIn("要修", line("streaming_json"))
        self.assertNotIn("要修", line("windows_probe"))


if __name__ == "__main__":
    unittest.main()

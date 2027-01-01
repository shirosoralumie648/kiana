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

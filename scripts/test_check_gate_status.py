"""gate_status 收集重试才过的测试，以及复盘里 3 天阈值提示。"""

import unittest
from unittest import mock

import daily_review
import devloop
import gate_status


def flaky(name):
    return f"2026-12-22T01:00:00.0000000Z    FLAKY 2/3 [  12.4s] ( 4/99) {name}\n"


class RetryJobs(unittest.TestCase):
    """绿色任务里重试才过的测试，只有跑 nextest 带重试的任务才去读日志。"""

    JOBS = [
        dict(id=1, name="verify", conclusion="success", steps=[]),
        dict(id=2, name="check-windows", conclusion="success", steps=[]),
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

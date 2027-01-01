import copy
import importlib.util
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

spec = importlib.util.spec_from_file_location(
    "work_resume_score", Path(__file__).parents[1] / "suites/work-resume/score.py"
)
score = importlib.util.module_from_spec(spec)
spec.loader.exec_module(score)


def snapshot(version=1):
    return {
        "version": version,
        "stateDir": "/tmp/run",
        "maxParallel": 4,
        "maxRework": 2,
        "alias": "work-auto",
        "goal": "goal",
        "project": "/tmp/example",
        "createdAtMs": 1,
        "tickets": [
            {"id": "a", "objective": "first", "state": "accepted", "attempts": 1},
            {"id": "b", "objective": "second", "state": "running", "attempts": 1},
        ],
    }


class CompareTests(unittest.TestCase):
    def test_recorded_retries_only_for_previously_accepted_tickets(self):
        before = snapshot()
        after = copy.deepcopy(before)
        after["tickets"][0]["attempts"] = 3
        after["tickets"][1]["attempts"] = 2
        result = score.compare(before, after)
        self.assertEqual(result["recorded_new_attempts"], 2)
        self.assertEqual(result["accepted_tickets"][0]["ticket"], "a")

    def test_unchanged_counter_is_recorded_zero(self):
        self.assertEqual(score.compare(snapshot(), snapshot())["recorded_new_attempts"], 0)

    def test_rejects_regression_missing_ticket_and_wrong_run(self):
        for change in ("regression", "missing", "identity"):
            before = snapshot()
            after = copy.deepcopy(before)
            if change == "regression":
                after["tickets"][0]["attempts"] = 0
            elif change == "missing":
                after["tickets"].pop()
            else:
                after["createdAtMs"] = 2
            with self.subTest(change=change), self.assertRaises(ValueError):
                score.compare(before, after)

    def test_matrix_has_twelve_cells(self):
        cells = score.matrix("running", "unchanged")
        self.assertEqual(len(cells), 12)
        self.assertEqual(sum(cell["snapshot_pair_supplied"] for cell in cells), 1)

    def test_only_forward_or_same_version(self):
        for old, new in ((1, 1), (1, 2), (2, 2)):
            with self.subTest(old=old, new=new):
                self.assertEqual(score.compare(snapshot(old), snapshot(new))["recorded_new_attempts"], 0)
        for old, new in ((2, 1), (0, 1), (1, 3), (True, 2), (1, 2.0), ("1", 2)):
            with self.subTest(old=old, new=new), self.assertRaises(ValueError):
                score.compare(snapshot(old), snapshot(new))

    def test_rejects_invalid_or_mismatched_identity_on_either_side(self):
        for field, value in (
            ("createdAtMs", True),
            ("createdAtMs", 1.0),
            ("createdAtMs", 2**64),
            ("goal", " "),
            ("project", "other"),
            ("stateDir", "/different"),
            ("maxParallel", 5),
            ("maxRework", 1),
            ("alias", "other"),
            ("tickets", []),
        ):
            changed = snapshot(2)
            changed[field] = value
            for pair in ((changed, snapshot(2)), (snapshot(2), changed)):
                with self.subTest(field=field, value=value), self.assertRaises(ValueError):
                    score.compare(*pair)

    def test_validates_even_unaccepted_tickets(self):
        for field, value in (
            ("objective", "different"),
            ("id", "a"),
            ("state", "accepteD"),
            ("attempts", 0),
            ("attempts", -1),
            ("attempts", True),
            ("attempts", 1.0),
            ("attempts", 2**32),
            ("attempts", "1"),
        ):
            after = snapshot(2)
            after["tickets"][1][field] = value
            with self.subTest(field=field, value=value), self.assertRaises(ValueError):
                score.compare(snapshot(2), after)

    def test_distinct_tickets_and_attempts_across_reordering(self):
        before = snapshot(2)
        before["tickets"][1]["state"] = "accepted"
        after = copy.deepcopy(before)
        after["tickets"].reverse()
        after["tickets"][0]["attempts"] += 1
        after["tickets"][1]["attempts"] += 2
        result = score.compare(before, after)
        self.assertEqual(result["tickets_with_new_attempts"], 2)
        self.assertEqual(result["recorded_new_attempts"], 3)
        self.assertEqual(result["accepted_tickets"][0]["recorded_new_attempts"], 2)


class CommandTests(unittest.TestCase):
    def run_pair(self, before, after, change="unchanged"):
        with tempfile.TemporaryDirectory() as folder:
            a, b = Path(folder) / "before", Path(folder) / "after"
            a.write_text(json.dumps(before), encoding="utf-8")
            b.write_text(after, encoding="utf-8")
            return subprocess.run(
                [sys.executable, score.__file__, a, b, "--point", "running", "--change", change],
                capture_output=True,
                text=True,
                check=False,
            )

    def test_alerts_for_repeated_attempts_without_echoing_launch_data(self):
        after = snapshot(2)
        after["tickets"][0]["attempts"] = 3
        after["pendingTake"] = {"ticket": "b", "token": "private-fixture"}
        result = self.run_pair(snapshot(), json.dumps(after))
        self.assertEqual(result.returncode, 3)
        self.assertNotIn("pendingTake", result.stdout + result.stderr)
        self.assertNotIn("private-fixture", result.stdout + result.stderr)
        report = json.loads(result.stdout)
        self.assertEqual(report["versions"], [1, 2])
        self.assertEqual(report["unchanged_alerts"], ["new_attempts_on_accepted_tickets"])
        self.assertEqual(report["snapshot_comparison"]["tickets_with_new_attempts"], 1)
        self.assertEqual(report["snapshot_comparison"]["recorded_new_attempts"], 2)
        cells = [(c["point"], c["change"]) for c in report["matrix"] if c["snapshot_pair_supplied"]]
        self.assertEqual(cells, [("running", "unchanged")])

    def test_loss_without_counter_increase_is_a_distinct_alert(self):
        for state in ("failed", "cancelled", "needs_review", "reworked", "running", "accepted_manual"):
            after = snapshot(2)
            after["tickets"][0]["state"] = state
            with self.subTest(state=state):
                result = self.run_pair(snapshot(2), json.dumps(after))
                self.assertEqual(result.returncode, 3)
                report = json.loads(result.stdout)
                self.assertEqual(report["unchanged_alerts"], ["lost_acceptance"])
                self.assertEqual(report["snapshot_comparison"]["lost_acceptance"], ["a"])
                self.assertEqual(report["snapshot_comparison"]["recorded_new_attempts"], 0)

    def test_no_alert_does_not_certify_execution(self):
        for change, delta in (("unchanged", 0), ("interface", 1)):
            after = snapshot(2)
            after["tickets"][0]["attempts"] += delta
            result = self.run_pair(snapshot(2), json.dumps(after), change)
            self.assertEqual(result.returncode, 0)
            report = json.loads(result.stdout)
            self.assertEqual(report["unchanged_alerts"], [])
            self.assertIn("process_restart", report["unverified"])
            self.assertEqual(report["snapshot_comparison"]["recorded_new_attempts"], delta)

    def test_invalid_input_emits_no_report(self):
        for bad in (json.dumps(snapshot(1)), '{"private-fixture":1,"private-fixture":2}', '{"field":NaN}', "not json"):
            result = self.run_pair(snapshot(2), bad)
            self.assertEqual(result.returncode, 1)
            self.assertEqual(result.stdout, "")
            self.assertIn("invalid input", result.stderr)
            self.assertNotIn("private-fixture", result.stderr)


if __name__ == "__main__":
    unittest.main()

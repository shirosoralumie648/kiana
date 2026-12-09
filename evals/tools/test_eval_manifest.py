"""Offline contract tests for the matrix and attempt ledger."""

import copy
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
from eval_manifest import generate_plan, reconcile


def spec():
    return {
        "run_id": "pilot", "products": ["kiana", "codex", "claude-code"],
        "suites": [{"suite": "switch", "tasks": ["csv"], "conditions": ["serial", "switch"], "repeats": 2}],
    }


class ManifestTests(unittest.TestCase):
    def setUp(self):
        self.plan = generate_plan(spec())
        self.first_id = self.plan["trials"][0]["trial_id"]

    def record(self, **overrides):
        return dict({"trial_id": self.first_id, "attempt": 1, "status": "completed"}, **overrides)

    def test_matrix_and_stable_identity(self):
        trials = self.plan["trials"]
        self.assertEqual(len(trials), 12)
        self.assertEqual(len({row["trial_id"] for row in trials}), 12)
        alternate = spec()
        alternate["products"].reverse()
        ids = {row["trial_id"] for row in generate_plan(alternate)["trials"]}
        self.assertEqual(ids, {row["trial_id"] for row in trials})
        alternate["run_id"] = "pilot-2"
        self.assertTrue(ids.isdisjoint(row["trial_id"] for row in generate_plan(alternate)["trials"]))

    def test_rejects_duplicate_dimensions_and_malformed_plans(self):
        duplicate = spec()
        duplicate["suites"][0]["tasks"] += ["csv"]
        with self.assertRaisesRegex(ValueError, "duplicate"):
            generate_plan(duplicate)
        bad_plan = copy.deepcopy(self.plan)
        bad_plan["trials"][0]["condition"] = "different"
        with self.assertRaisesRegex(ValueError, "trial ID"):
            reconcile(bad_plan, [])

    def test_unobserved_missing_and_explicit_not_started(self):
        plan = self.plan
        records = [
            self.record(cost_usd=0.1),
            self.record(trial_id=plan["trials"][1]["trial_id"], status="not_started"),
            self.record(trial_id=plan["trials"][2]["trial_id"], reward=1, cost_usd=0.2),
            self.record(trial_id=plan["trials"][3]["trial_id"], reward=0),
        ]
        summary = reconcile(plan, records)["first"]
        self.assertEqual(summary["planned"], 12)
        self.assertEqual(summary["started_trials"], 3)
        self.assertEqual(summary["outcomes"], {
            "unobserved": 8, "not_started": 1, "missing_reward": 1, "passed": 1, "failed": 1,
        })
        self.assertEqual(summary["passed_per_planned"], 1 / 12)
        self.assertEqual(summary["passed_per_autonomous_scored"], 1 / 2)
        self.assertAlmostEqual(summary["known_cost_usd"], 0.3)
        self.assertEqual(summary["attempts_missing_cost"], 1)
        self.assertIsNone(summary["complete_cost_usd"])

    def test_valid_infra_replacement_preserves_first_and_costs(self):
        plan = {**self.plan, "trials": self.plan["trials"][:1]}
        first = self.record(status="infra_error", evidence="gateway.log", cost_usd=0.07)
        second = self.record(attempt=2, reward=1, cost_usd=0.12)
        report = reconcile(plan, [second, first, first])
        self.assertEqual(report["first"]["passed_per_planned"], 0)
        self.assertEqual(report["adjusted"]["passed_per_planned"], 1)
        self.assertEqual(report["adjusted"]["executed_attempts"], 2)
        self.assertEqual(report["adjusted"]["complete_cost_usd"], 0.19)
        self.assertEqual(report["trials"][0]["attempts"], [first, second])

    def test_missing_replacement_cannot_erase_error(self):
        first = self.record(status="infra_error", evidence="shared-failure")
        second = self.record(attempt=2, status="not_started")
        report = reconcile(self.plan, [first, second])
        self.assertEqual(report["adjusted"]["outcomes"]["infra_error"], 1)
        self.assertEqual(report["adjusted"]["started_trials"], 1)

    def test_agent_timeout_and_assistance_never_count_as_autonomous_pass(self):
        report = reconcile(self.plan, [self.record(status="agent_timeout", reward=1)])
        self.assertEqual(report["first"]["passed_per_planned"], 0)
        report = reconcile(self.plan, [self.record(assisted=True, reward=1)])
        self.assertEqual(report["first"]["outcomes"]["assisted"], 1)
        self.assertEqual(report["first"]["autonomous_scored_trials"], 0)

    def test_fail_closed_on_unknown_conflict_and_disallowed_retry(self):
        cases = [
            [self.record(trial_id="other")],
            [self.record(reward=0), self.record(reward=1)],
            [self.record(reward=0), self.record(attempt=2, reward=1)],
            [self.record(status="infra_error"), self.record(attempt=2, reward=1)],
            [self.record(attempt=2, reward=1)], [self.record(attempt=True)],
            [self.record(cost_usd=float("nan"))], [self.record(reward=True)],
        ]
        for records in cases:
            with self.subTest(records=records), self.assertRaises(ValueError):
                reconcile(self.plan, records)

    def test_public_cli_round_trip(self):
        script = Path(__file__).with_name("eval_manifest.py")
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            config = root / "spec.json"
            config.write_text(json.dumps(spec()))
            output = subprocess.check_output([sys.executable, script, "plan", config])
            plan = root / "plan.json"
            plan.write_bytes(output)
            receipts = root / "attempts.jsonl"
            receipts.write_text(json.dumps(self.record(reward=1, cost_usd=0)) + "\n")
            output = subprocess.check_output([sys.executable, script, "reconcile", plan, receipts])
            self.assertEqual(json.loads(output)["first"]["outcomes"]["passed"], 1)


if __name__ == "__main__":
    unittest.main()

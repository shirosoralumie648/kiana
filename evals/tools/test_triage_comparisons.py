from pathlib import Path
import unittest

from triage_engine import TrialOutcome, build_triage, summarize_agent


def record(agent, status, cost):
    return TrialOutcome(agent=agent, task_id="example", trial_name="trial", trial_dir=Path("trial"),
                        status=status, reward=1 if status == "Passed" else None, duration_sec=10.0,
                        input_tokens=10, cache_tokens=0, output_tokens=2, cost_usd=cost, exception_type=None)


class TriageComparisonTests(unittest.TestCase):
    def test_missing_product_is_not_a_confirmed_win_or_all_fail(self):
        for status in ("Passed", "AgentFailed"):
            result = build_triage({"kiana": [record("kiana", status, 0.1)], "codex": []}, "kiana", 1, {})
            self.assertEqual(result["kiana_only_wins"], [])
            self.assertEqual(result["all_fail_tasks"], [])

    def test_missing_cost_keeps_lower_bound_and_all_failed_spend(self):
        rows = [record("kiana", "Passed", 0.2), record("kiana", "InfraError", 0.3),
                record("kiana", "Invalid", None)]
        summary = summarize_agent(rows, 1)
        self.assertEqual(summary["known_cost_usd"], 0.5)
        self.assertIsNone(summary["cost_per_passed_usd"])

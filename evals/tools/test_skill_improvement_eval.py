import unittest
from unittest.mock import patch

from skill_improvement_cases import traces, workload
from skill_improvement_eval import (
    METHODS,
    REQUIRED_FAMILIES,
    attribute,
    attribution_trial,
    schedule,
    score_holdout,
    summarize_attribution,
)


class AttributionTrialTest(unittest.TestCase):
    def setUp(self):
        self.traces = {trace["id"]: trace for trace in traces()}

    def test_routes_include_evidence_from_earliest_matching_deviation(self):
        trace = self.traces["two-deviations"]
        tool, selection = trace["steps"]
        trace["steps"][:0] = [dict(selection, observed=False), dict(selection, assertion="other")]
        self.assertEqual(attribute(trace), {
            "cause": "tool", "verifier": "independent-check", "first_deviation": tool["ref"],
        })

    def test_unverified_or_missing_evidence_is_undetermined(self):
        for key in ("bad-verifier", "weak-evidence"):
            with self.subTest(key=key):
                self.assertEqual(attribute(self.traces[key])["cause"], "undetermined")

    def test_handbook_diagnosis_requires_verified_inputs_and_route(self):
        for field in ("input_verified", "route_verified", "rule_defect"):
            with self.subTest(field=field):
                trace = self.traces["missing-unit-rule"]
                self.assertEqual(attribute(trace)["cause"], "handbook")
                trace["steps"][-1][field] = False
                self.assertEqual(attribute(trace)["cause"], "undetermined")
                trace["steps"][-1][field] = True

    def test_controlled_comparison_and_cost_scope(self):
        rows, shared = attribution_trial(None)
        summary = summarize_attribution(rows)
        self.assertEqual(shared, {"passed": True, "usage": []})
        self.assertEqual(summary["failure_category"]["manual_edits_to_wrong_skill"], 5)
        self.assertEqual(summary["evidence"]["manual_edits_to_wrong_skill"], 0)
        self.assertEqual(summary["evidence"]["holdout_pass_rate"], 1)
        self.assertIsNone(summary["evidence"]["measured_tokens"])


class SchedulingTrialTest(unittest.TestCase):
    def setUp(self):
        self.dev, self.holdout = workload()

    def test_holdout_is_disjoint_and_arms_have_equal_budget(self):
        held_ids = {task["id"] for task in self.holdout}
        for method in METHODS:
            arm = schedule(self.dev, method, 14)
            with self.subTest(method=method):
                self.assertTrue(held_ids.isdisjoint(row["id"] for row in arm["exploration"]))
                self.assertEqual(arm["max_budget"], 14)
                self.assertLessEqual(arm["exploration_observations"], 14)

    def test_routine_successes_do_not_hide_rare_failures(self):
        stopped = schedule(self.dev[:12], "failure_first_stop", 14)
        self.assertEqual(stopped["stop_reason"], "pool_exhausted")
        self.assertEqual(stopped["missing_failure_families"], ["boundary", "refund"])
        original = schedule(self.dev, "original", 14)
        self.assertEqual(original["missing_failure_families"], ["boundary"])

    def test_stability_observations_follow_latest_validated_revision(self):
        arm = schedule(self.dev, "failure_first_stop", 14)
        self.assertEqual(arm["stop_reason"], "covered_and_two_quiet_windows")
        self.assertEqual(set(arm["families_exercised_after_revision"]), REQUIRED_FAMILIES)
        last_revision = max(i for i, row in enumerate(arm["exploration"])
                            if row.get("candidate_retest") and row["passed"])
        self.assertGreaterEqual(len(arm["exploration"][last_revision + 1:]), 6)

    def test_failed_candidate_stays_unresolved_and_counts_against_budget(self):
        tasks = [task for task in self.dev if task["family"] == "refund"]
        with patch("skill_improvement_eval.evaluate", return_value=(False, {"status": "ok"})):
            arm = schedule(tasks, "failure_first_stop", 3)
        self.assertEqual(arm["patches"], [])
        self.assertEqual(arm["unresolved_failure_families"], ["refund"])
        self.assertEqual(arm["exploration_observations"], 3)

    def test_transport_error_supplies_neither_failure_nor_coverage(self):
        with patch("skill_improvement_eval.evaluate", return_value=(None, {"status": "timeout"})):
            arm = schedule(self.dev, "failure_first_stop", 10)
        self.assertEqual(arm["families_exercised"], [])
        self.assertEqual(arm["failure_families_observed"], [])
        self.assertEqual(arm["stop_reason"], "budget")

    def test_ungraded_holdout_is_reported_separately_from_regression(self):
        baseline = {task["id"]: True for task in self.holdout}
        arm = schedule(self.dev, "uniform", 14)
        with patch("skill_improvement_eval.evaluate", return_value=(None, {"status": "timeout"})):
            score_holdout(arm, self.holdout, baseline, None)
        self.assertEqual(arm["holdout_regressions"], 0)
        self.assertEqual(arm["holdout_ungraded"], 9)


if __name__ == "__main__":
    unittest.main()

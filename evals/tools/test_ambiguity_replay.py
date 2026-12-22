from dataclasses import replace
import unittest
from evals.tools.ambiguity_replay import BASE, FIRST, LAST, compare, run


class Sensitivity(unittest.TestCase):
    def test_no_trial_of_unsafe_inputs(self):
        for q in [replace(LAST, deterministic=False), replace(LAST, read_only=False),
                  replace(LAST, units="hours"), replace(LAST, month="2026-10")]:
            self.assertEqual(compare(BASE, FIRST, q, 10)["scans"], 0)
        self.assertEqual(compare(replace(BASE, local=False), FIRST, LAST, 10)["scans"], 0)
        self.assertEqual(compare(BASE, FIRST, LAST, 10, deadline_ns=0)["reason"], "budget exhausted")

    def test_exact_delta_without_saved_rows(self):
        rows = {r["case"]: r["trial"] for r in run()["rows"]}
        self.assertEqual(rows["three_changes"]["only_a"], [3, 4, 5])
        self.assertEqual(rows["same_titles"]["only_b"], [2])
        self.assertEqual(rows["order_irrelevant"]["decision"], "proceed")
        self.assertEqual(rows["order_matters"]["decision"], "clarify")
        self.assertEqual(rows["timeout"]["scans"], 2)

    def test_metrics(self):
        result = run()["metrics"]
        self.assertEqual(result["trial"]["correct"], 10)
        self.assertEqual(result["ask_every_time"]["unnecessary_clarify"], 3)
        self.assertEqual(result["pick_first"]["missed_clarify"], 7)

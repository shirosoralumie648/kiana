import unittest

from paired_report import report


class ReportTests(unittest.TestCase):
    def test_equal_task_weight_and_switch_contrast(self):
        rows = []
        for task, repeats in (("a", 2), ("b", 1)):
            for repeat in range(1, repeats + 1):
                for product in ("a", "b"):
                    for cond in ("switch", "serial"):
                        outcome = "passed" if cond == "serial" or product == "a" or task == "b" else "failed"
                        rows.append(dict(suite="s", task=task, repeat=repeat, product=product,
                                         condition=cond, first_outcome=outcome))
        data = report({"run_id": "r", "trials": rows})["comparisons"]
        self.assertEqual([r["difference_pp"] for r in data], [0, 50, -50])
        self.assertEqual(data[1]["planned_pairs"], 3)
        with self.assertRaises(ValueError):
            report({"run_id": "r", "trials": rows[:-1]})

    def test_pending_receipt_does_not_award_an_opponent_a_win(self):
        rows = [dict(suite="s", task="t", repeat=1, product=product, condition=condition,
                     first_outcome="unobserved" if (product, condition) == ("b", "switch") else "passed")
                for product in ("a", "b") for condition in ("serial", "switch")]
        results = report({"run_id": "r", "trials": rows})
        self.assertTrue(results["provisional"])
        self.assertEqual([x["difference_pp"] for x in results["comparisons"]], [0, None, None])

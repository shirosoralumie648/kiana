import unittest
from evals.tools.closure_replay import BASE, MATCH, SCOPE, decide, run, score


class ClosureTests(unittest.TestCase):
    def test_controls(self):
        metrics = run()["metrics"]["rule"]
        self.assertTrue(metrics["triple"])
        self.assertEqual(metrics["joint"], 12)

    def test_incomplete_or_conflicting_evidence(self):
        for patch in ({"pages": [1, 1]}, {"pages": [2]}, {"total_pages": 0},
                      {"snapshot": None}, {"authorized": False}, {"month": "2025-12"}):
            self.assertEqual(decide(SCOPE, {**BASE, **patch}, [])["answer"], "unknown")
        self.assertEqual(decide(SCOPE, BASE, [MATCH, {**MATCH, "value": "none"}])["answer"], "unknown")

    def test_errors_are_not_successful_abstentions(self):
        rows = run()["rows"]["rule"]
        rows[0]["response"] = None
        rows[1]["response"]["source"] = "other"
        stats = score(rows)
        self.assertFalse(stats["triple"])
        self.assertEqual(stats["invalid"], 1)
        self.assertEqual(stats["unscoped"], 2)

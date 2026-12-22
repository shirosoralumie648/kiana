import unittest
from dataclasses import replace

from evals.tools.dependency_cone_diagnostic import FILES, capture, diagnostic, run


class ConeTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.receipt = capture()
        cls.report = run(cls.receipt, 2)

    def test_real_compiler_inputs_and_command(self):
        self.assertEqual(self.receipt.tests, 1)
        self.assertIn("invoice", self.receipt.command)
        self.assertIn("src/service/rate.rs", self.receipt.dependencies)
        self.assertNotIn("src/unreferenced.rs", self.receipt.dependencies)

    def test_replay_truth_including_transitive_changes_and_abstention(self):
        for row in self.report["cases"]:
            wanted = {None: "unknown", True: "stale", False: "fresh"}[row["expected_stale"]]
            self.assertEqual(row["cone"]["state"], wanted, row["case"])
        stats = self.report["metrics"]
        self.assertGreater(stats["whole"]["false_stale"], stats["cone"]["false_stale"])
        self.assertGreater(stats["subject"]["missed_stale"], 0)
        self.assertEqual(stats["cone"]["missed_stale"], 0)

    def test_missing_evidence_is_unknown_and_input_snapshots_stay_intact(self):
        incomplete = replace(self.receipt, dependencies=frozenset())
        self.assertEqual(diagnostic(incomplete, FILES, "cone")[0], "unknown")
        self.assertEqual(diagnostic(self.receipt, FILES, "whole")[0], "fresh")

from dataclasses import replace
from pathlib import Path
import tempfile
import unittest

from repair_fork import (
    DEPENDENCY, SOURCE, Fixture, batch, capture, prepare, run_check, verify, OBSERVED,
)


class RepairFork(unittest.TestCase):
    def run_batch(self, policy, **kwargs):
        with tempfile.TemporaryDirectory() as root:
            return batch(Path(root), policy, Fixture("independent-test", setup_ms=0, **kwargs))

    def test_two_isolated_solutions_pass(self):
        for policy in ("cold", "early", "late"):
            row = self.run_batch(policy)
            self.assertEqual(row["accepted"], 2)
            self.assertEqual(row["distinct_accepted"], 2)
            self.assertEqual(row["budget_used"], 10 if policy == "cold" else 8)
            self.assertEqual(row["branches"][1]["launch"], "cold" if policy == "cold" else "inherited")

    def test_wrong_first_policy_only_changes_late_launch(self):
        for policy, launch in (("early", "inherited"), ("late", "source_or_input_mismatch")):
            row = self.run_batch(policy, first_hypothesis="constant")
            self.assertEqual(row["branches"][1]["launch"], launch)
            self.assertFalse(row["branches"][0]["accepted"])
            self.assertTrue(row["branches"][1]["accepted"])

    def test_budget_and_snapshot_validation(self):
        row = self.run_batch("early", budget=7)
        self.assertEqual(row["branches"][1]["launch"], "remaining_budget")
        self.assertIsNone(row["branches"][1]["accepted"])
        for fixture, expected in (
            ({"allowed": False}, "no_permission"),
            ({"second_dependency": DEPENDENCY + "-v2"}, "dependency_mismatch"),
            ({"second_version": "next"}, "version_mismatch"),
            ({"snapshot_age_ms": 60_000}, "expired"),
        ):
            row = self.run_batch("early", **fixture)
            self.assertEqual(row["branches"][1]["launch"], expected)
            self.assertTrue(row["branches"][1]["accepted"])

    def test_wrong_failure_and_unisolated_destination_are_rejected(self):
        with tempfile.TemporaryDirectory() as root:
            source = Path(root)
            prepare(source, 0)
            (source / "subtotal.py").write_text(SOURCE.replace("values[:-1]", "[]"))
            with self.assertRaisesRegex(ValueError, "wrong target failure"):
                capture(source, run_check(source, [OBSERVED]), 0)
            (source / "subtotal.py").write_text(SOURCE)
            snapshot = capture(source, run_check(source, [OBSERVED]), 0)
            self.assertEqual(verify(snapshot, Fixture("fixture"), source, source), "not_isolated")
            with tempfile.TemporaryDirectory() as other:
                self.assertEqual(
                    verify(replace(snapshot, target_receipt="unrelated"),
                           Fixture("fixture"), source, Path(other)),
                    "wrong_target_failure",
                )

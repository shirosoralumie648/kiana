"""Verify identity and deadline boundaries for original DVC and Dask receipts."""
from collections import Counter
from pathlib import Path
import unittest

import public_delivery_claims as delivery


class ReceiptStateTests(unittest.TestCase):
    def setUp(self):
        self.job = {
            "trial_id": "evo-dvc-high-formal-dec01-a__deepseek-v4.1-flash__kiana__r1",
            "product": "kiana", "model": "workbuddy/deepseek-v4.1-flash", "repeat": 1,
        }
        self.plan = {
            "stage": "formal", "instance": "iterative__dvc_3.12.0_3.13.0",
            "timeout_seconds": 5400, "effort": "high", "jobs": [self.job],
            "image": "sha256:" + "5" * 64, "prompt_sha256": "1" * 64,
            "files": {"gateway_models.json": "2" * 64},
        }
        self.task = {"repo": "iterative/dvc", "base_commit": "3" * 40, "problem_statement": "Release."}
        self.receipt = {
            "status": "submitted", "reward": None, "agent_seconds": 651.72,
            "task": self.plan["instance"], "base_commit": self.task["base_commit"],
            "wiretap_tag": self.job["trial_id"], "model": self.job["model"], "product": self.job["product"],
            "timeout": 5400, "requested_effort": "high", "effective_effort": "high",
            "image": self.plan["image"], "profile_sha256": "2" * 64, "prompt_sha256": "1" * 64,
            "turn": {
                "channel": "main", "resumed": False, "work_id": 1, "product": "kiana",
                "session_id": "2167f341-52d0-4ba1-acf1-b99c72b50136", "elapsed_seconds": 650.,
            },
        }

    def state(self, receipt):
        return delivery.receipt_state(receipt, self.plan, self.job, self.task)

    def test_missing_has_no_claim_of_attempt_or_submission(self):
        self.assertEqual(self.state(None), "missing_receipt")

    def test_submitted_before_and_at_the_original_deadline(self):
        self.assertEqual(self.state(self.receipt), "submitted")
        self.assertEqual(self.state({**self.receipt, "agent_seconds": 5400.0}), "submitted")

    def test_submitted_after_deadline_is_separate_even_with_valid_native_turn(self):
        self.assertEqual(self.state({**self.receipt, "agent_seconds": 5400.001}),
                         "submitted_outside_window")

    def test_rejects_even_one_mismatched_protocol_or_identity_field(self):
        for field, other in {
            "task": "dask__dask_2023.6.0_2023.6.1", "product": "codex",
            "model": "workbuddy/glm-5.3-flash", "wiretap_tag": self.job["trial_id"] + "-replay",
            "timeout": 5401, "base_commit": "4" * 40, "image": "sha256:" + "6" * 64,
            "prompt_sha256": "7" * 64, "profile_sha256": "8" * 64,
            "requested_effort": "low", "effective_effort": "low",
        }.items():
            with self.subTest(field=field), self.assertRaises(ValueError):
                self.state({**self.receipt, field: other})


class IncrementTests(unittest.TestCase):
    def row(self, tag, digest=None):
        return {'trial_id': tag, 'answer_state': 'answer' if digest else 'running',
                'terminal': {'text_sha256': digest} if digest else None}

    def test_original_identity_and_text_must_both_be_frozen(self):
        old = [self.row('a', 'first'), self.row('b')]
        self.assertEqual(delivery.new_text_ids(old, old), set())
        self.assertEqual(delivery.new_text_ids(old, [self.row('a','first'), self.row('b','new')]), {'b'})
        for rows in ([self.row('a','changed'), self.row('b')], [self.row('a'), self.row('b')],
                     [self.row('a','first'), self.row('c')], [*old,old[0]]):
            with self.subTest(rows=rows), self.assertRaises(ValueError):
                delivery.new_text_ids(old, rows)


@unittest.skipUnless((Path("/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a") / "plan.json").is_file(),
                     "frozen public engineering plans are unavailable")
class PublicPlanTests(unittest.TestCase):
    def test_original_registered_jobs_are_balanced_and_unique(self):
        cells = list(delivery.cohort(delivery.DATA))
        self.assertEqual(len(cells), 36)
        self.assertEqual(len({job["trial_id"] for _, _, job, _ in cells}), 36)
        self.assertEqual(Counter(root.name for root, _, _, _ in cells), {
            "evo-dask-high-formal-dec01-a": 18, "evo-dvc-high-formal-dec01-a": 18,
        })
        coordinates = Counter((plan["instance"], job["product"], job["model"], job["repeat"])
                              for _, plan, job, _ in cells)
        self.assertEqual(set(coordinates.values()), {1})
        self.assertEqual({job["repeat"] for _, _, job, _ in cells}, {1, 2, 3})
        for root, plan, job, task in cells:
            self.assertIn(job, plan["jobs"])
            self.assertTrue(job["trial_id"].startswith(root.name + "__"))
            self.assertEqual(len(task["base_commit"]), 40)


if __name__ == "__main__":
    unittest.main()

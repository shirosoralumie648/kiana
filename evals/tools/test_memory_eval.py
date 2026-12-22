"""Offline tests for layered memory scoring and paired calibration."""
import copy
import unittest

from memory_store_replay import validate_pairs
from memory_calibrate import DEPTHS, check_pairs, paired_interval, select_memory, summarize
from memory_eval import apply_turns, grade, receipt, replay
from memory_eval_cases import calibration_cases, lifecycle_cases


class LayeredMemoryTests(unittest.TestCase):
    def setUp(self):
        self.cases = {case["id"]: case for case in lifecycle_cases()}

    def test_lifecycle_cases_match_independently_annotated_steps(self):
        for case in self.cases.values():
            with self.subTest(case=case["id"]):
                self.assertEqual(apply_turns(case), case["checkpoints"])
                for row in replay(case):
                    result = grade(case, row)
                    self.assertIs(result["storage_ok"], True)
                    self.assertIs(result["delivery_ok"], True)
                    self.assertIs(result["answer_ok"], True)
                    self.assertEqual(result["trace"]["api_calls"], 0)

    def test_correct_answer_does_not_hide_wrong_write_or_missing_delivery(self):
        case = self.cases["correct"]
        row = copy.deepcopy(next(replay(case)))
        row["stored"][0]["version"] = 1
        row["receipt"] = receipt([])
        result = grade(case, row)
        self.assertIs(result["answer_ok"], True)
        self.assertIs(result["storage_ok"], False)
        self.assertIs(result["delivery_ok"], False)
        self.assertEqual(result["incorrect_updates"], 1)
        self.assertEqual(result["missed_delivery"], 1)

    def test_fixture_labels_are_independent_of_writes_and_pairs_cannot_be_lost(self):
        case = self.cases["correct"]
        row = next(replay(case))
        row["stored"][0]["fact"] = "different-field"
        self.assertFalse(grade(case, row)["storage_ok"])
        with self.assertRaises(ValueError):
            validate_pairs([row, row], [case["id"]], ["correct", "empty"])
        self.assertEqual(self.cases["derived"]["checkpoints"][0][0]["version"], 1)

    def test_stale_receipt_and_same_named_cross_layer_entry_do_not_count(self):
        case = self.cases["add"]
        row = next(replay(case))
        item = row["receipt"]["recalled"][0]
        item["stale"] = True
        row["receipt"]["recalled"].append({**item, "layer": "user_global", "stale": False})
        result = grade(case, row)
        self.assertEqual(result["missed_delivery"], 1)
        self.assertEqual(result["unexpected_delivery"], 1)

    def test_delivered_correct_storage_wrong_answer_classified_separately(self):
        case = self.cases["conflict"]
        row = next(replay(case))
        row["answer"] = {"weekday": "Friday"}
        result = grade(case, row)
        self.assertTrue(result["storage_ok"] and result["delivery_ok"])
        self.assertTrue(result["wrong_application"])

    def test_forget_cascade_and_explicit_current_instruction(self):
        self.assertEqual(apply_turns(self.cases["forget-derived"])[-1], [])
        override = self.cases["current-override"]
        rows = list(replay(override))
        self.assertEqual([row["answer"]["format"] for row in rows], ["PDF"] * 3)

    def test_final_correct_write_does_not_hide_intermediate_wrong_write(self):
        case = self.cases["correct"]
        row = copy.deepcopy(next(replay(case)))
        row["checkpoints"][0][0]["source"] = "unexpected-source"
        result = grade(case, row)
        self.assertFalse(result["storage_ok"])
        self.assertTrue(result["delivery_ok"] and result["answer_ok"])
        self.assertEqual(result["failed_write_steps"], [1])

    def test_duplicate_delivery_and_private_trace_fields(self):
        case = self.cases["correct"]
        row = copy.deepcopy(next(replay(case)))
        row["receipt"]["recalled"] *= 2
        row["trace"] = {"api_calls": 2, "status": "ok", "answer": "do not emit"}
        result = grade(case, row)
        self.assertFalse(result["delivery_ok"])
        self.assertEqual(result["duplicate_delivery"], 1)
        self.assertEqual(result["trace"]["api_calls"], 2)
        self.assertNotIn("answer", result["trace"])


class MemoryCalibrationTests(unittest.TestCase):
    def rows(self):
        # This is an analysis-only test fixture, never reported as measurements.
        return [
            {"id": task["id"], "split": task["split"], "family": task["family"],
             "repeat": repeat, "depth": depth, "gradable": True,
             "correct": task["family"] == "simple" or depth >= 5,
             "constraint_fraction": int(task["family"] == "simple" or depth >= 5),
             "delivered_count": depth,
             "trace": {"status": "test_fixture", "api_calls": 0, "elapsed_ms": 0,
                       "prompt_tokens": depth, "output_tokens": None, "provider_charge": None}}
            for task in calibration_cases() for repeat in range(2) for depth in DEPTHS
        ]

    def test_fixed_order_zero_recall_and_budget(self):
        task = next(calibration_cases())
        self.assertEqual(select_memory({"ranked": None}, 0, 512), [])
        self.assertEqual(select_memory(task, 8, 0), [])
        for depth in DEPTHS:
            self.assertEqual(select_memory(task, depth, 512), task["ranked"][:depth])

    def test_missing_and_duplicate_arms_rejected(self):
        rows = self.rows()
        with self.assertRaisesRegex(ValueError, "all five"):
            check_pairs(rows[1:])
        with self.assertRaisesRegex(ValueError, "duplicate"):
            check_pairs([*rows, rows[0]])

    def test_holdout_separate_and_low_sample_protects_default(self):
        rows = self.rows()
        report = summarize(rows)
        self.assertEqual(report["uniform_calibration_depth"], 5)
        simple = report["families"]["simple"]
        self.assertEqual(simple["calibration_chosen_depth"], 0)
        self.assertEqual(simple["suggested_depth"], 5)
        self.assertEqual(simple["reason"], "too_few_distinct_tasks")
        self.assertIsNone(simple["arms"]["holdout"][5]["mean_output_tokens"])

    def test_bootstrap_counts_distinct_tasks_not_repetitions(self):
        pairs = {key: value for key, value in check_pairs(self.rows()).items()
                 if key[0] == "holdout" and key[1] == "multi"}
        delta = paired_interval(pairs, 5, 0)
        self.assertEqual(delta["distinct_tasks"], 4)
        self.assertEqual(delta["cluster_bootstrap_95pct"], [1, 1])

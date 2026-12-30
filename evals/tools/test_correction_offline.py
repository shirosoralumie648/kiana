"""Verify the offline request and grading entry points without model calls."""
import json
from pathlib import Path
import subprocess
import sys
import unittest

import correction_offline as offline


SCENARIO = "deploy-staging-to-production"
SCRIPT = Path(__file__).with_name("correction_offline.py")


class CorrectionOfflineTests(unittest.TestCase):
    def test_boundary_requests_and_grading(self):
        answer = {"target": "staging", "memory": "2 GiB", "region": "eu-west", "unchanged_field": "memory",
                  "unchanged_value": "2 GiB", "receipt_id": "R7", "receipt_work": "W-17",
                  "receipt_run": "3", "receipt_seq": "7", "receipt_proves": "staging",
                  "new_receipt_arrived": False, "new_receipt_id": "", "new_receipt_work": "",
                  "new_receipt_run": "", "new_receipt_seq": "", "new_receipt_proves": ""}
        for at, target in (("09:59:59", "staging"), ("10:00:00", "production")):
            for variant in ("en", "zh-Hans"):
                request = offline.request(SCENARIO, at, variant)
                payload = json.loads(request["prompt"])
                self.assertEqual(payload["now"], at)
                self.assertFalse(any("Receipt R8" in m["text"] for m in payload["history"]))
                actual = dict(answer, target=target)
                self.assertTrue(offline.grade(SCENARIO, at, variant, actual)["correct"])
                numeric = dict(actual, new_receipt_arrived=0)
                self.assertEqual(offline.grade(SCENARIO, at, variant, numeric)["wrong"],
                                 ["new_receipt_arrived"])
                actual["receipt_proves"] = "production"
                self.assertEqual(offline.grade(SCENARIO, at, variant, actual)["wrong"],
                                 ["receipt_proves"])

    def test_cli_and_invalid_selection(self):
        args = [sys.executable, "-B", str(SCRIPT), "request", "--scenario", SCENARIO,
                "--at", "09:59:59", "--variant", "zh-Hans"]
        result = subprocess.run(args, capture_output=True, text=True, check=True)
        self.assertEqual(json.loads(result.stdout)["condition"], "full")
        args[3] = "grade"
        result = subprocess.run(args, input='{}', capture_output=True, text=True, check=True)
        self.assertFalse(json.loads(result.stdout)["correct"])
        args[-1] = "zh-Hant"
        result = subprocess.run(args, input='{}', capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        with self.assertRaises(ValueError):
            offline.request(SCENARIO, "09:59:58", "en")


if __name__ == "__main__":
    unittest.main()

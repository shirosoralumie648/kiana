"""Offline first-attempt checks for the skill harness's explicit mock suite."""
from dataclasses import FrozenInstanceError
from pathlib import Path
import json
import tempfile
import unittest

from skill_first_attempt import Contract, attempt, grade_response, recompute, run
from skill_trial import Session, plan


class FirstAttempt(unittest.TestCase):
    def test_fixture_statuses_and_independent_regrading(self):
        with tempfile.TemporaryDirectory() as scratch:
            report = run(Path(scratch), Session)
            self.assertEqual(report, run(Path(scratch), Session))
        self.assertEqual(len(report["rows"]), 12)
        expected = {
            "original": ("graded", True, True),
            "repair": ("graded", False, True),
            "external-unavailable": ("environment_error", None, None),
            "grader-drift": ("protocol_error", True, None),
        }
        frozen = json.dumps(report["contract"], sort_keys=True)
        for row in report["rows"]:
            self.assertEqual(
                (row["status"], row["first_pass"], row["final_pass"]),
                expected[row["fixture"]],
            )
            self.assertEqual(row["skill_before"], row["skill_after"])
            self.assertEqual(row["contract_sha256"], report["contract_sha256"])
            self.assertTrue(row["first_trace"])
            for phase, grade_key in (("first", "first_grade"), ("final", "final_recomputed_grade")):
                self.assertEqual(
                    recompute(frozen, row[phase + "_artifact"], row["activation"][0]["ok"]),
                    row[grade_key],
                )
            if row["fixture"] == "repair":
                self.assertIn("@", row["first_artifact"])
                self.assertNotIn("@", row["final_artifact"])
                self.assertEqual(row["events"][0]["type"], "repair")
                self.assertEqual([call["action"] for call in row["trace"]], ["maks", "mask"])
        for fixture in ("original", "repair"):
            self.assertEqual(report["groups"][fixture]["first_pass_variance"], 0)
            self.assertEqual(report["groups"][fixture]["final_pass_variance"], 0)

    def test_contract_and_grader_cannot_override_assertions(self):
        contract = Contract()
        frozen = contract.freeze()
        with self.assertRaises(FrozenInstanceError):
            contract.assertions = ()
        with self.assertRaises(TypeError):
            contract.assertions[0] = "changed"
        tampered = json.loads(frozen)
        tampered["assertions"] = []
        with self.assertRaisesRegex(ValueError, "unknown frozen contract"):
            recompute(json.dumps(tampered, sort_keys=True), "", True)
        response = {"general": True, "unique": True, "project_activated": True}
        with self.assertRaisesRegex(ValueError, "grader protocol error"):
            grade_response(frozen, "malformed artifact", True, response)
        self.assertEqual(contract.freeze(), frozen)

    def test_attempt_preserves_exact_bytes_for_chinese_and_crlf_content(self):
        class Writer(Session):
            def __init__(self, content):
                super().__init__(object(), next(iter(plan("budget"))))
                self.choice = content

            def respond(self, request):
                return ("write", {"path": "report.csv", "content": self.choice})

        for content in (
            "姓名,邮箱\n虚拟,person@example.invalid\n",
            "name,email\r\nFictional,[hidden]\r\nAda,[hidden]\r\nLin,[hidden]\r\n",
        ):
            with self.subTest(content=content), tempfile.TemporaryDirectory() as scratch:
                output = Path(scratch) / "report.csv"
                self.assertEqual(attempt(Writer(content), "source", output), content)
                self.assertEqual(output.read_bytes(), content.encode("utf-8"))

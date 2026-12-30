"""Offline accounting tests. No CLI build, model, proxy or grader runs here."""

import io
import json
import tempfile
import unittest
from contextlib import redirect_stdout
from decimal import Decimal
from pathlib import Path

import system_prompt_report as audit
from system_prompt_native import paired_results


def evidence(perfect=(), regress=(), repeats=3):
    tasks = audit.canonical_tasks()
    rows = []
    summary = {}
    for arm, digest in (("A", "a"), ("B", "b")):
        group = []
        for task, category in tasks.items():
            for r in range(1, repeats + 1):
                passed = not (arm == "A" and category in audit.TARGETS and category not in perfect and r == 1)
                if arm == "B" and category in regress:
                    passed = False
                group.append({
                    "task": task, "category": category, "arm": arm, "repeat": r,
                    "passed": passed, "invalid_reason": None, "instructions_sha256": [digest * 64],
                    "timed_out": False, "budget_exceeded": False, "usage_unknown": False,
                    "exit_code": 0, "model_calls": 1, "changed_files": 0, "elapsed_ms": 1,
                    "prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2, "cost_usd": "0",
                })
        rows.extend(group)
        count = sum(row["passed"] for row in group)
        summary[arm] = {
            "arm": arm, "binary_sha256": digest * 64, "trials": len(group),
            "passed": count, "pass_rate": count / len(group), "cost_usd": "0",
            "prompt_tokens": len(group), "completion_tokens": len(group), "total_tokens": len(group) * 2,
        }
    return {
        "schema": 2, "mode": "real", "comparison": "native", "suite": "system-prompt",
        "system_flag": None, "variant": None, "started_at": "2026-12-30T00:00:00+00:00",
        "model": "private", "tasks": list(tasks), "repeats": repeats, "summary": summary,
        "planned_trials": len(rows), "completed_trials": len(rows), "skipped_trials": 0,
        "budget_stopped": False, "usage_unknown": False, "trials": rows,
        "total_cost_usd": "0", "estimated_cost_usd": "0", "max_cost_usd": None,
        "tariff_usd_per_million": {"input": "0", "output": "0", "cacheRead": "0"},
        **paired_results([{"id": t, "category": c} for t, c in tasks.items()], repeats, rows),
    }


class ReportTests(unittest.TestCase):
    def test_zero_cost_cannot_hide_positive_output_tariff(self):
        report = evidence()
        report["tariff_usd_per_million"]["output"] = "1"
        result = audit.assess(report)
        self.assertEqual(result["status"], "insufficient_evidence")
        self.assertIn("trial_cost_mismatch", result["errors"])
        self.assertEqual(result["invalid_trial_numbers"], list(range(1, 145)))
        self.assertEqual(result["overall"]["paired"], 0)

    def test_integer_cache_read_cost_boundaries(self):
        row = {"prompt_tokens": 3, "completion_tokens": 2}
        for regular, cache in (("2.5", "0.5"), ("0.5", "2.5")):
            rates = {"input": Decimal(regular), "cacheRead": Decimal(cache), "output": Decimal("1")}
            for charge in ("0.0000035", "0.0000055", "0.0000075", "0.0000095"):
                self.assertTrue(audit.possible_cost(dict(row, cost_usd=charge), rates))
            for charge in ("0.0000034999999", "0.0000045", "0.0000095000001"):
                self.assertFalse(audit.possible_cost(dict(row, cost_usd=charge), rates))
        rates = {"input": Decimal("0.1"), "cacheRead": Decimal("0.1"), "output": Decimal("0.5")}
        self.assertTrue(audit.possible_cost(dict(row, cost_usd="0.00000130"), rates))
        self.assertFalse(audit.possible_cost(dict(row, cost_usd="0.00000131"), rates))

    def test_valid_paid_report_and_offsetting_errors(self):
        report = evidence()
        report["tariff_usd_per_million"] = {"input": "0.1", "cacheRead": "0.01", "output": "0.5"}
        for row in report["trials"]:
            row["cost_usd"] = "0.00000051"
        for group in report["summary"].values():
            group["cost_usd"] = "0.00003672"
        for group in report["categories"].values():
            group["cost_usd"] = {"A": "0.00000306", "B": "0.00000306"}
        report["total_cost_usd"] = "0.00007344"
        report["estimated_cost_usd"] = "0.144"
        self.assertEqual(audit.assess(report)["status"], "score_met")
        report["trials"][0]["cost_usd"] = "0.00000050"
        report["trials"][1]["cost_usd"] = "0.00000052"
        result = audit.assess(report)
        self.assertEqual(result["invalid_trial_numbers"], [1, 2])
        self.assertEqual(result["status"], "insufficient_evidence")

    def test_full_score_and_extra_rounds(self):
        for rounds in (3, 4):
            report = evidence(repeats=rounds)
            report["trials"].reverse()
            result = audit.assess(report)
            self.assertEqual(result["status"], "score_met")
            self.assertEqual(result["overall"]["passed"], {"A": 24 * rounds - 6, "B": 24 * rounds})
            self.assertEqual(result["categories"]["ask-only"]["paired"], rounds * 2)

    def test_equal_total_and_three_improvements_meet_score(self):
        report = evidence(regress=("fix-bug",))
        report["max_cost_usd"] = ".05"
        result = audit.assess(report)
        self.assertEqual(result["overall"]["passed"], {"A": 66, "B": 66})
        self.assertEqual(result["status"], "score_met")

    def test_each_category_must_improve_and_total_must_hold(self):
        for category in audit.TARGETS:
            result = audit.assess(evidence(perfect=[category]))
            self.assertEqual(result["status"], "score_not_met")
            self.assertTrue(result["categories"][category]["baseline_perfect"])
            self.assertNotIn(category, result["improved_targets"])
        result = audit.assess(evidence(regress=("add-feature", "fix-bug")))
        self.assertEqual(result["status"], "score_not_met")
        self.assertFalse(result["overall_not_worse"])

    def test_partial_report_and_duplicate_rows_cannot_pass(self):
        report = evidence()
        task = report["tasks"].pop()
        report["trials"] = [row for row in report["trials"] if row["task"] != task]
        report["trials"][1] = report["trials"][0]
        result = audit.assess(report)
        self.assertEqual(result["status"], "insufficient_evidence")
        self.assertEqual(result["missing_tasks"], [task])
        self.assertEqual(result["invalid_trial_numbers"], [1, 2])
        self.assertEqual(result["overall"]["paired"], 67)
        self.assertIsNone(result["overall"]["baseline_perfect"])
        self.assertIsNone(result["improved_targets"])
        self.assertEqual(result["missing_rounds"][report["tasks"][0]]["A"]["observed"], [3])

    def test_invalid_evidence_is_excluded_from_both_sides(self):
        for key, value in (("category", "private"), ("arm", "private"), ("repeat", True),
                           ("timed_out", True), ("exit_code", 1), ("usage_unknown", True),
                           ("budget_exceeded", True), ("invalid_reason", "private"), ("passed", 1),
                           ("instructions_sha256", []), ("model_calls", 0), ("total_tokens", 0)):
            with self.subTest(key=key):
                report = evidence()
                report["trials"][0][key] = value
                result = audit.assess(report)
                self.assertEqual(result["status"], "insufficient_evidence")
                self.assertEqual(result["overall"]["paired"], 71)
                self.assertNotIn("private", json.dumps(result))

    def test_rejects_inconsistent_evidence(self):
        report = evidence()
        report["summary"]["B"]["binary_sha256"] = report["summary"]["A"]["binary_sha256"]
        report["categories"]["ask-only"]["passed"]["A"] = 0
        report["summary"]["A"]["passed"] = 0
        report["pairs"][0]["A"] = "fail"
        report["total_cost_usd"] = "1"
        for row in report["trials"]:
            row["instructions_sha256"] = ["a" * 64]
        result = audit.assess(report)
        self.assertEqual(result["status"], "insufficient_evidence")
        self.assertEqual(set(result["errors"]), {
            "same_build", "identical_initial_instructions", "categories_mismatch",
            "summary_mismatch", "pairs_mismatch", "cost_mismatch",
        })

    def test_incomplete_and_unsupported_reports(self):
        for key, value in (("schema", 1), ("mode", "fake"), ("comparison", None),
                           ("budget_stopped", True), ("repeats", 2), ("repeats", 10**9),
                           ("model", ""), ("complete", False), ("skipped_trials", 1)):
            with self.subTest(key=key):
                self.assertEqual(audit.assess(dict(evidence(), **{key: value}))["status"],
                                 "insufficient_evidence")

    def test_cli_codes_and_privacy(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "private"
            for code, data in ((0, json.dumps(evidence())), (1, json.dumps(evidence(regress=("add-feature", "fix-bug")))),
                               (2, '{"schema":1,"schema":2}'), (2, 'private')):
                path.write_text(data, encoding="utf-8")
                with redirect_stdout(io.StringIO()) as output:
                    self.assertEqual(audit.main([str(path)]), code)
                self.assertNotIn("private", output.getvalue())

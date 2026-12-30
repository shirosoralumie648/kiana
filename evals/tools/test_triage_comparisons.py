import json
from itertools import combinations
import subprocess
import sys
import tempfile
from pathlib import Path
import unittest

from triage_engine import TrialOutcome, build_triage, summarize_agent


def record(agent, status, cost):
    return TrialOutcome(agent=agent, task_id="example", trial_name="trial", trial_dir=Path("trial"),
                        status=status, reward=1 if status == "Passed" else None, duration_sec=10.0,
                        input_tokens=10, cache_tokens=0, output_tokens=2, cost_usd=cost, exception_type=None)


class TriageComparisonTests(unittest.TestCase):
    @staticmethod
    def _receipt_bytes(statuses, prefix):
        return [json.dumps({
            "task_name": "same",
            "trial_name": f"{prefix}-{index}",
            "agent_result": {"metadata": {
                "termination_reason": "做完", "eval_tier": "task"}},
            "verifier_result": {"rewards": {
                "reward": 1 if status == "Passed" else 0}},
        }, ensure_ascii=False).encode("utf-8")
            for index, status in enumerate(statuses, 1)]

    @staticmethod
    def _write_receipts(root, receipts):
        for index, data in enumerate(receipts, 1):
            trial_dir = root / f"{index:02d}"
            trial_dir.mkdir(parents=True)
            (trial_dir / "result.json").write_bytes(data)

    def test_k_estimators_use_all_valid_trials_without_replacement(self):
        for outcomes, expected in (
            (("Passed", "Passed", "Passed", "AgentFailed"), (0.25, 1.0)),
            (("Passed", "AgentFailed", "AgentFailed", "AgentFailed"), (0.0, 0.75)),
        ):
            with self.subTest(outcomes=outcomes):
                selected = list(combinations(outcomes, 3))
                enumerated = (
                    sum(all(status == "Passed" for status in group) for group in selected)
                    / len(selected),
                    sum(any(status == "Passed" for status in group) for group in selected)
                    / len(selected),
                )
                summary = summarize_agent([record("kiana", s, 0.1) for s in outcomes], 3)
                actual = summary["pass_pow_k"], summary["pass_at_k_ref"]
                self.assertEqual(actual, expected)
                self.assertEqual(actual, enumerated)

    def test_directory_permutation_does_not_change_k_estimates(self):
        with tempfile.TemporaryDirectory() as temporary:
            base = Path(temporary)
            script = Path(__file__).with_name("triage_engine.py")
            cases = (
                (("Passed", "Passed", "Passed", "AgentFailed"), (0.25, 1.0)),
                (("Passed", "AgentFailed", "AgentFailed", "AgentFailed"), (0.0, 0.75)),
                (("Passed", "Passed", "Passed", "Passed"), (1.0, 1.0)),
            )
            for case_no, (statuses, expected) in enumerate(cases):
                with self.subTest(statuses=statuses):
                    receipt_bytes = self._receipt_bytes(statuses, "turn")
                    reference_bytes = self._receipt_bytes(("Passed",) * 4, "ref-turn")
                    reports = []

                    for order_no, ordered_receipts in enumerate(
                            (receipt_bytes, list(reversed(receipt_bytes)))):
                        root = base / f"case-{case_no}-order-{order_no}"
                        self._write_receipts(root, ordered_receipts)
                        reference_root = base / f"reference-{case_no}-order-{order_no}"
                        self._write_receipts(reference_root, reference_bytes)

                        out_dir = base / f"out-{case_no}-{order_no}"
                        completed = subprocess.run(
                            [sys.executable, str(script), "--agent", f"kiana={root}",
                             "--agent", f"reference={reference_root}", "--primary", "kiana",
                             "--k", "3", "--out-dir", str(out_dir)],
                            capture_output=True, text=True, check=False)
                        self.assertEqual(completed.returncode, 0, completed.stderr)
                        report = json.loads((out_dir / "triage_report.json").read_bytes())
                        reports.append(report)
                        summary = report["agent_summaries"]["kiana"]
                        self.assertEqual(summary["valid_trials"], 4)
                        self.assertEqual((summary["pass_pow_k"], summary["pass_at_k_ref"]), expected)
                        ref_summary = report["agent_summaries"]["reference"]
                        self.assertEqual(ref_summary["valid_trials"], 4)
                        self.assertEqual((ref_summary["pass_pow_k"],
                                          ref_summary["pass_at_k_ref"]), (1.0, 1.0))
                        markdown = (out_dir / "triage_report.md").read_text(encoding="utf-8")
                        pass_at_1 = statuses.count("Passed") / len(statuses)
                        self.assertIn(
                            f"| `kiana` | 1 | 4 | {pass_at_1 * 100:.1f}% | "
                            f"{expected[0] * 100:.1f}% |", markdown)
                        self.assertIn("| `reference` | 1 | 4 | 100.0% | 100.0% |", markdown)
                        self.assertEqual(report["differential_counts"]["kiana_only_regressions"],
                                         1 if expected[0] < 1 else 0)

                    for agent in ("kiana", "reference"):
                        self.assertEqual(reports[0]["agent_summaries"][agent],
                                         reports[1]["agent_summaries"][agent])
                    self.assertEqual(reports[0]["differential_counts"],
                                     reports[1]["differential_counts"])

    def test_under_sampled_task_remains_unverified_after_excluding_infra(self):
        rows = [record("kiana", "Passed", 0.1), record("kiana", "AgentFailed", 0.1),
                record("kiana", "InfraError", 0.1)]
        summary = summarize_agent(rows, 3)
        self.assertIsNone(summary["pass_pow_k"])
        self.assertIsNone(summary["pass_at_k_ref"])

    def test_exactly_k_and_all_pass_are_one_hundred_percent(self):
        summary = summarize_agent([record("kiana", "Passed", 0.1) for _ in range(3)], 3)
        self.assertEqual(summary["pass_pow_k"], 1.0)
        self.assertEqual(summary["pass_at_k_ref"], 1.0)

    def test_cli_exact_k_matches_enumeration_and_under_k_is_unverified(self):
        with tempfile.TemporaryDirectory() as temporary:
            base = Path(temporary)
            script = Path(__file__).with_name("triage_engine.py")
            reference = self._receipt_bytes(("Passed",) * 4, "ref-turn")

            exact_statuses = ("Passed", "Passed", "AgentFailed")
            exact_receipts = self._receipt_bytes(exact_statuses, "exact-turn")
            selected = list(combinations(exact_statuses, 3))
            expected = (
                sum(all(status == "Passed" for status in group) for group in selected)
                / len(selected),
                sum(any(status == "Passed" for status in group) for group in selected)
                / len(selected),
            )

            for name, kiana_receipts, wanted in (
                ("exact-k", exact_receipts, expected),
                ("under-k", self._receipt_bytes(("Passed", "Passed"), "short-turn"),
                 (None, None)),
            ):
                kiana_root = base / f"{name}-kiana"
                reference_root = base / f"{name}-reference"
                self._write_receipts(kiana_root, kiana_receipts)
                self._write_receipts(reference_root, reference)
                out_dir = base / f"{name}-out"
                completed = subprocess.run(
                    [sys.executable, str(script), "--agent", f"kiana={kiana_root}",
                     "--agent", f"reference={reference_root}", "--primary", "kiana",
                     "--k", "3", "--out-dir", str(out_dir)],
                    capture_output=True, text=True, check=False)
                self.assertEqual(completed.returncode, 0, completed.stderr)
                report = json.loads((out_dir / "triage_report.json").read_bytes())
                summary = report["agent_summaries"]["kiana"]
                self.assertEqual((summary["pass_pow_k"], summary["pass_at_k_ref"]), wanted)
                markdown = (out_dir / "triage_report.md").read_text(encoding="utf-8")
                if name == "exact-k":
                    self.assertIn("| `kiana` | 1 | 3 | 66.7% | 0.0% |", markdown)
                    self.assertEqual(report["differential_counts"]["kiana_only_regressions"], 1)
                else:
                    self.assertIn("| `kiana` | 1 | 2 | 100.0% | UNVERIFIED |", markdown)
                    self.assertEqual(summary["valid_trials"], 2)
                    self.assertEqual(report["agent_summaries"]["reference"]["pass_pow_k"], 1.0)

    def test_non_positive_k_is_rejected_by_api_and_cli(self):
        for k in (0, -1):
            with self.subTest(k=k):
                with self.assertRaisesRegex(ValueError, "k must be >= 1"):
                    summarize_agent([], k)

        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary) / "jobs"
            root.mkdir()
            script = Path(__file__).with_name("triage_engine.py")
            for k in ("0", "-1"):
                with self.subTest(cli_k=k):
                    completed = subprocess.run(
                        [sys.executable, str(script), "--agent", f"kiana={root}",
                         "--k", k, "--out-dir", str(Path(temporary) / f"out-{k}")],
                        capture_output=True, text=True, check=False)
                    self.assertEqual(completed.returncode, 2)
                    self.assertIn("argument --k: must be >= 1", completed.stderr)

    def test_missing_product_is_not_a_confirmed_win_or_all_fail(self):
        for status in ("Passed", "AgentFailed"):
            result = build_triage({"kiana": [record("kiana", status, 0.1)], "codex": []}, "kiana", 1, {})
            self.assertEqual(result["kiana_only_wins"], [])
            self.assertEqual(result["all_fail_tasks"], [])

    def test_missing_cost_keeps_lower_bound_and_all_failed_spend(self):
        rows = [record("kiana", "Passed", 0.2), record("kiana", "InfraError", 0.3),
                record("kiana", "Invalid", None)]
        summary = summarize_agent(rows, 1)
        self.assertEqual(summary["known_cost_usd"], 0.5)
        self.assertIsNone(summary["cost_per_passed_usd"])

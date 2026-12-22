import unittest
from dataclasses import replace

from evals.tools.evidence_stall import EvidenceStall, LoopGuardBaseline, fixture_call, fixtures, run


class EvidenceStallTests(unittest.TestCase):
    def test_annotations_and_unchanged_outcomes(self):
        report = run()
        metrics = report["metrics"]
        self.assertEqual(metrics["evidence_stall"]["true_reminders"], 3)
        self.assertEqual(metrics["evidence_stall"]["missed_reminders"], 0)
        self.assertEqual(metrics["evidence_stall"]["false_reminders"], 0)
        self.assertEqual(metrics["no_reminder"]["missed_reminders"], 3)
        self.assertEqual(metrics["loop_guard"]["missed_reminders"], 2)
        self.assertEqual(metrics["loop_guard"]["false_reminders"], 7)
        for policy in metrics.values():
            self.assertEqual(policy["budget_exhausted"], 3)
            self.assertEqual(policy["correct_completion"], 3)
            self.assertEqual(policy["false_completion"], 0)
            self.assertEqual(policy["tool_calls"], 42)
            self.assertEqual(policy["extra_calls"], 21)
        renamed = [replace(fixture, name=str(n)) for n, fixture in enumerate(fixtures())]
        self.assertEqual(run(renamed)["metrics"], metrics)

    def test_reminder_reports_new_evidence_and_retains_receipts(self):
        report = run()
        fixture = report["rows"][0]
        reminder, = fixture["reminders"]["evidence_stall"]
        self.assertEqual(reminder["missing"], ["archive", "receipt", "review", "signoff"])
        self.assertEqual(reminder["lastAdded"], {
            "callId": "call-1", "evidence": {"suite": "fixture://suite"}
        })
        self.assertEqual(reminder["status"], "unverified")
        self.assertEqual(fixture["fixture"]["calls"], fixtures()[0].calls)

    def test_wait_persists_and_starts_new_window_at_expiration(self):
        detector = EvidenceStall()
        calls = [fixture_call(n, waiting_until=5 if n == 2 else None) for n in range(1, 9)]
        alerts = [n for n, call in enumerate(calls, 1)
                  if detector.observe("run", call["now"], call["end"])]
        self.assertEqual(alerts, [7])

    def test_run_target_and_returning_version_have_independent_windows(self):
        detector = EvidenceStall()
        for n, (run_id, target, version) in enumerate([
            ("A", "artifact", "v1"), ("A", "artifact", "v1"),
            ("B", "artifact", "v1"), ("A", "other", "v1"), ("A", "artifact", "v2"),
            ("A", "artifact", "v1"), ("A", "artifact", "v1"),
            ("B", "artifact", "v1"), ("A", "other", "v1"),
        ], 1):
            event = fixture_call(n, target=target, version=version)["end"]
            self.assertIsNone(detector.observe(run_id, n, event))
        event = fixture_call(10, version="v1")["end"]
        self.assertEqual(detector.observe("A", 10, event)["group"],
                         ("A", "v1", "artifact", "release"))

    def test_unknown_malformed_and_nonterminal_events_are_ignored(self):
        detector = EvidenceStall()
        for event_name in ("tool_execution_start", "tool_execution_update", "tool_execution_end"):
            event = fixture_call(1)["end"]
            event["type"] = event_name
            event["result"]["structuredContent"]["check"] = "undefined"
            self.assertIsNone(detector.observe("run", 1, event))
        event = fixture_call(2)["end"]
        event["result"]["structuredContent"]["normalWait"] = {"until": "later"}
        self.assertIsNone(detector.observe("run", 2, event))
        event = fixture_call(3, text_only=True)["end"]
        event["result"] = fixture_call(3)["end"]["result"]
        self.assertIsNone(detector.observe("run", 3, event))
        self.assertFalse(detector.observations)

    def test_reference_churn_does_not_reset_last_added(self):
        detector = EvidenceStall()
        for n in range(1, 4):
            event = fixture_call(n, evidence=("suite",))["end"]
            event["result"]["structuredContent"]["evidence"]["suite"] = f"fixture://receipt-{n}"
            reminder = detector.observe("run", n, event)
        self.assertEqual(reminder["lastAdded"]["evidence"], {"suite": "fixture://receipt-1"})

    def test_identical_output_baseline_requires_same_call_and_result(self):
        baseline = LoopGuardBaseline()
        for n in range(1, 5):
            call = fixture_call(n, params=0)
            call["end"]["result"]["content"][0]["text"] = "same"
            signals = baseline.observe(call["start"], call["end"])
        self.assertIn("action_stagnation", signals)
        self.assertIn("consecutive_tool_calls", signals)
        call = fixture_call(5, params=1)
        self.assertNotIn("action_stagnation", baseline.observe(call["start"], call["end"]))

    def test_false_completion_is_counted_for_unverified_fixture(self):
        fixture = replace(fixtures()[-2], recorded_outcome="complete")
        report = run([fixture])
        self.assertEqual(report["metrics"]["evidence_stall"]["false_completion"], 1)


if __name__ == "__main__":
    unittest.main()

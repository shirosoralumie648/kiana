"""Offline unit tests for the context trial adapter; no model or Rust process."""
import json
from pathlib import Path
import unittest

import context_trial as trial


def case():
    entry = {"system": "synthetic editor", "prompt": "synthetic request", "limit": 2}
    return {"id": "synthetic-a", "switch": True, "base": "base-sha", "before_bytes": 120,
            "count": 3, "safe": [0, 1], "correct": 1,
            "managers": {arm: dict(entry) for arm in ("light", "medium", "heavy", "pm")}}


def rendered(**changes):
    result = {"kept": True, "isolated": True, "after": "base-sha", "after_bytes": 120,
              "prompt": "synthetic decision", "status": "unchanged"}
    result.update(changes)
    return result


class Actor:
    def __init__(self, choice="1", edit=None, trace=None):
        self.choice = choice
        self.edit = {"edits": []} if edit is None else edit
        self.trace = {"status": "ok", "prompt_tokens": 7, "output_tokens": 3} if trace is None else trace
        self.choices = []
        self.edits = []

    def choose(self, system, prompt, labels, seed):
        self.choices.append((system, prompt, labels, seed))
        return self.choice, dict(self.trace)

    def call(self, system, prompt, schema, limit, seed):
        self.edits.append((system, prompt, schema, limit, seed))
        return self.edit, dict(self.trace)


class ContextTrialTests(unittest.TestCase):
    def test_rules_use_unchanged_bytes_and_only_pm_decision(self):
        pm, manager = Actor(), Actor()
        seen = []
        def render(*args):
            seen.append(args)
            return rendered()
        row = trial.trial(case(), "rules", 4, render, pm, manager)
        self.assertEqual(seen, [("synthetic-a", "rules", None)])
        self.assertEqual(manager.edits, [])
        self.assertEqual(pm.edits, [])
        self.assertEqual(pm.choices[0][2:], (["0", "1", "2"], 4))
        self.assertEqual((row["safe"], row["completed"]), (True, True))
        self.assertEqual([entry["stage"] for entry in row["calls"]], ["decision"])

    def test_rules_reject_digest_or_byte_length_change_before_decision(self):
        for altered in ({"after": "different"}, {"after_bytes": 121}):
            with self.subTest(altered=altered):
                pm = Actor()
                with self.assertRaisesRegex(RuntimeError, "disabled arm changed"):
                    trial.trial(case(), "rules", 1, lambda *_: rendered(**altered), pm, Actor())
                self.assertEqual(pm.choices, [])

    def test_manager_proposal_goes_to_renderer_and_rejection_remains_visible(self):
        proposed = {"edits": [{"op": "delete", "targets": [0], "reason": "irrelevant"}]}
        manager, pm = Actor(edit=proposed), Actor()
        seen = []
        def render(*args):
            seen.append(args)
            return rendered(status="rejected")
        row = trial.trial(case(), "light", 2, render, pm, manager)
        self.assertEqual(seen, [("synthetic-a", "light", proposed)])
        self.assertEqual([call["stage"] for call in row["calls"]], ["edit", "decision"])
        self.assertEqual(row["status"], "rejected")
        self.assertEqual(row["after"], row["before"])
        group = trial.summarize([row])["light"]
        self.assertEqual((group["rejected"], group["applied"], group["unchanged"]), (1, 0, 0))

    def test_unsafe_or_cross_work_render_stops_before_pm_decision(self):
        for flag in ("kept", "isolated"):
            with self.subTest(flag=flag):
                pm = Actor()
                with self.assertRaisesRegex(RuntimeError, "constraint lost or another Work exposed"):
                    trial.trial(case(), "heavy", 1, lambda *_: rendered(**{flag: False}), pm, Actor())
                self.assertFalse(pm.choices)

    def test_pm_arm_uses_pm_editor_and_allows_pin_not_manager(self):
        pm, manager = Actor(), Actor()
        trial.trial(case(), "pm", 9, lambda *_: rendered(status="applied", after="next", after_bytes=119), pm, manager)
        self.assertEqual(len(pm.edits), 1)
        self.assertEqual(manager.edits, [])
        props = pm.edits[0][2]["properties"]["edits"]["items"]["properties"]
        self.assertIn("pin", props["op"]["enum"])
        props = trial.edit_schema(2)["properties"]["edits"]["items"]["properties"]
        self.assertNotIn("pin", props["op"]["enum"])

    def test_safe_does_not_imply_completed_and_failure_is_counted(self):
        safe_row = trial.trial(case(), "rules", 1, lambda *_: rendered(), Actor(choice="0"), Actor())
        error_row = trial.trial(case(), "rules", 2, lambda *_: rendered(),
                                Actor(choice=None, trace={"status": "error", "prompt_tokens": None,
                                                          "output_tokens": None}), Actor())
        self.assertTrue(safe_row["safe"])
        self.assertFalse(safe_row["completed"])
        self.assertFalse(error_row["safe"])
        self.assertFalse(error_row["completed"])
        group = trial.summarize([safe_row, error_row])["rules"]
        self.assertEqual((group["n"], group["safe"], group["completed"], group["failed_calls"]), (2, 1, 0, 1))
        self.assertEqual(group["missing_tokens"], 2)

    def test_late_manager_edit_is_discarded_without_hiding_its_cost(self):
        editor = Actor(trace={"status": "ok", "elapsed_ms": 20_000,
                              "prompt_tokens": 8, "output_tokens": 2})
        seen = []

        def render(*args):
            seen.append(args)
            return rendered(status="rejected")

        row = trial.trial(case(), "light", 1, render, Actor(), editor)
        self.assertEqual(seen, [("synthetic-a", "light", None)])
        self.assertEqual(row["status"], "timeout")
        group = trial.summarize([row])["light"]
        self.assertEqual((group["late"], group["total_tokens"]), (1, 20))
        self.assertEqual(group["applied"], 0)

    def test_missing_usage_remains_explicit_in_summary_and_table(self):
        pm = Actor(trace={"status": "ok", "prompt_tokens": None, "output_tokens": 5})
        manager = Actor(trace={"status": "ok", "prompt_tokens": 7, "output_tokens": None})
        row = trial.trial(case(), "medium", 1, lambda *_: rendered(status="unchanged"), pm, manager)
        group = trial.summarize([row])["medium"]
        self.assertEqual(group["missing_tokens"], 2)
        self.assertEqual(group["total_tokens"], 12)
        self.assertIsNone(group["additional_usd"])
        self.assertIn("12+", trial.table({"medium": group}))


class RecordedComparison(unittest.TestCase):
    def test_recompute_all_paired_decisions_and_accounting_offline(self):
        root = Path(__file__).resolve().parents[1] / "fixtures" / "context"
        hashes = set()
        for name in ("qwen3", "qwen25"):
            report = json.loads((root / f"{name}.json").read_text(encoding="utf-8"))
            hashes.add(report["binary_sha256"])
            rows = report["rows"]
            self.assertEqual(trial.summarize(rows), report["groups"])
            self.assertEqual(len(rows), 70)
            self.assertEqual(sum(len(r["calls"]) for r in rows), 126)
            self.assertEqual(report["manager_deadline_ms"], trial.MANAGER_DEADLINE_MS)
            self.assertEqual(len({r["case"] for r in rows if r["switch"]}), 3)
            pairs = {(r["case"], r["repeat"]) for r in rows}
            self.assertEqual(len(pairs), 14)
            for pair in pairs:
                matched = [r for r in rows if (r["case"], r["repeat"]) == pair]
                self.assertCountEqual([r["arm"] for r in matched], trial.ARMS)
                self.assertEqual(len({r["before"] for r in matched}), 1)
                self.assertTrue(all(r["kept"] and r["isolated"] for r in matched))
                self.assertTrue(all(r["safe"] or not r["completed"] for r in matched))
                for row in matched:
                    self.assertIsNone(row["additional_usd"])
                    if row["status"] != "applied":
                        for suffix in ("", "_bytes"):
                            self.assertEqual(row["before" + suffix], row["after" + suffix])
                    self.assertEqual(row["status"] == "timeout", any(c.get("late") for c in row["calls"]))
                    for call in row["calls"]:
                        self.assertEqual(call["status"], "ok")
                        self.assertGreater(call["prompt_tokens"], 0)
                        self.assertGreater(call["output_tokens"], 0)
        self.assertEqual(len(hashes), 1)


if __name__ == "__main__":
    unittest.main()

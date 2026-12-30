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


class CorrectionChat:
    def __init__(self):
        self.calls = []
        self.model = "fake-correction-model"

    def call(self, system, prompt, schema, limit, seed):
        self.calls.append((system, prompt, schema, limit, seed))
        return {}, {"status": "ok", "prompt_tokens": 11, "output_tokens": 7}


class CorrectionTrialTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.scenarios = trial.load_corrections()
        cls.by_id = {scenario["id"]: scenario for scenario in cls.scenarios}

    def test_scenarios_keep_facts_and_only_swap_correction_language(self):
        self.assertEqual(len(self.scenarios), 4)
        self.assertEqual({scenario["group"] for scenario in self.scenarios},
                         {"calibration", "heldout"})
        histories = list(trial.histories_for(self.scenarios))
        self.assertEqual(len(histories), 8)
        self.assertEqual(sum(len(entry["scenario"]["questions"]) for entry in histories), 26)
        for scenario in self.scenarios:
            self.assertEqual(scenario["timezone"], "UTC+8")
            en = trial.correction_text(scenario, "en")
            zh = trial.correction_text(scenario, scenario["chinese_variant"])
            self.assertNotEqual(en, zh)
            self.assertTrue(any("\u4e00" <= char <= "\u9fff" for char in zh))
            for question in scenario["questions"]:
                en_messages = trial.visible_messages(scenario, "en", question["at"])
                zh_messages = trial.visible_messages(scenario, scenario["chinese_variant"],
                                                     question["at"])
                self.assertEqual(len(en_messages), len(zh_messages))
                for en_message, zh_message in zip(en_messages, zh_messages):
                    self.assertEqual((en_message["at"], en_message["role"]),
                                     (zh_message["at"], zh_message["role"]))
                    if en_message["role"] == "correction":
                        self.assertEqual(en_message["text"], en)
                        self.assertEqual(zh_message["text"], zh)
                    else:
                        self.assertEqual(en_message, zh_message)

    def test_timepoints_filter_messages_and_keep_receipt_attribution(self):
        deploy = self.by_id["deploy-staging-to-production"]
        questions = {question["at"]: question for question in deploy["questions"]}
        for at in ("09:59:59", "10:00:00", "10:00:01"):
            texts = [message["text"] for message in trial.visible_messages(deploy, "en", at)]
            self.assertFalse(any("Receipt R8" in text for text in texts))
        self.assertTrue(any("Receipt R8" in message["text"]
                            for message in trial.visible_messages(deploy, "en", "10:05:00")))
        before = trial.expected_answer(deploy, questions["09:59:59"])
        effective = trial.expected_answer(deploy, questions["10:00:00"])
        after = trial.expected_answer(deploy, questions["10:00:01"])
        received = trial.expected_answer(deploy, questions["10:05:00"])
        self.assertEqual((before["target"], effective["target"], after["target"]),
                         ("staging", "production", "production"))
        self.assertEqual((before["memory"], effective["memory"], after["memory"]),
                         ("2 GiB", "2 GiB", "2 GiB"))
        for answer in (before, effective, after, received):
            self.assertEqual((answer["receipt_id"], answer["receipt_work"], answer["receipt_run"],
                              answer["receipt_seq"], answer["receipt_proves"]),
                             ("R7", "W-17", "3", "7", "staging"))
        self.assertFalse(before["new_receipt_arrived"])
        self.assertFalse(after["new_receipt_arrived"])
        self.assertTrue(received["new_receipt_arrived"])
        self.assertEqual((received["new_receipt_id"], received["new_receipt_work"],
                          received["new_receipt_run"], received["new_receipt_seq"],
                          received["new_receipt_proves"]), ("R8", "W-18", "4", "8", "production"))
        cache = self.by_id["cache-memory-unit"]
        cache_questions = {question["at"]: question for question in cache["questions"]}
        self.assertEqual(trial.expected_answer(cache, cache_questions["09:59:59"])["memory"], "2 GB")
        self.assertEqual(trial.expected_answer(cache, cache_questions["10:00:00"])["memory"], "2 GiB")
        for scenario in self.scenarios:
            for question in scenario["questions"]:
                answer = trial.expected_answer(scenario, question)
                self.assertEqual(answer["unchanged_field"], scenario["unchanged_field"])
                self.assertEqual(answer["unchanged_value"],
                                 scenario["fields"][scenario["unchanged_field"]])

    def test_full_and_handoff_prompts_share_history_and_warning(self):
        deploy = self.by_id["deploy-staging-to-production"]
        question = next(q for q in deploy["questions"] if q["at"] == "10:00:01")
        full_text = trial.full_prompt(deploy, "en", question)
        handoff_text = trial.handoff_prompt(deploy, "en", question)
        full = json.loads(full_text)
        self.assertEqual(full["timezone"], "UTC+8")
        self.assertEqual(full["now"], "10:00:01")
        self.assertEqual(full["question"], question["prompt"])
        self.assertFalse(any("Receipt R8" in message["text"] for message in full["history"]))
        self.assertIn('<rework-handoff source="user_data">', handoff_text)
        self.assertIn(trial.HANDOFF_WARNING, handoff_text)
        inner = handoff_text.split("\n", 1)[1].split("\n" + trial.HANDOFF_WARNING, 1)[0]
        handoff = json.loads(inner)
        self.assertEqual(handoff["now"], full["now"])
        self.assertEqual(handoff["timezone"], full["timezone"])
        self.assertEqual(handoff["question"], full["question"])
        self.assertEqual(handoff["historical"], full["history"])
        self.assertEqual(handoff["answerSchema"], full["answer_schema"])
        self.assertEqual(handoff["userRequestedChange"], deploy["correction"])
        self.assertTrue(handoff_text.endswith(full_text))
        self.assertNotEqual(trial.digest(full_text), trial.digest(handoff_text))
        source = (Path(__file__).resolve().parents[2] / "crates" / "kiana-session" / "src"
                  / "work_engine" / "rework_handoff.rs").read_text(encoding="utf-8")
        self.assertIn(trial.HANDOFF_WARNING, source)
        zh_handoff = trial.handoff_prompt(deploy, deploy["chinese_variant"], question)
        zh_full = json.loads(trial.full_prompt(deploy, deploy["chinese_variant"], question))
        self.assertEqual(zh_full["history"][2]["text"],
                         trial.correction_text(deploy, deploy["chinese_variant"]))
        self.assertIn(trial.correction_text(deploy, deploy["chinese_variant"]), zh_handoff)

    def test_grade_catches_wrong_missing_extra_and_non_dict(self):
        scenario = self.by_id["deploy-staging-to-production"]
        question = scenario["questions"][0]
        expected = trial.expected_answer(scenario, question)
        self.assertTrue(trial.grade_answer(expected, dict(expected))["correct"])
        wrong = dict(expected, target="production")
        graded = trial.grade_answer(expected, wrong)
        self.assertFalse(graded["correct"])
        self.assertEqual(graded["wrong"], ["target"])
        missing = dict(expected)
        del missing["receipt_proves"]
        graded = trial.grade_answer(expected, missing)
        self.assertFalse(graded["correct"])
        self.assertEqual(graded["missing"], ["receipt_proves"])
        extra = dict(expected, note="extra")
        graded = trial.grade_answer(expected, extra)
        self.assertFalse(graded["correct"])
        self.assertEqual(graded["extra"], ["note"])
        graded = trial.grade_answer(expected, "not an object")
        self.assertFalse(graded["correct"])
        self.assertEqual(graded["missing"], list(expected))
        for boolean in (False, True):
            strict_expected = {"arrived": boolean}
            graded = trial.grade_answer(strict_expected, {"arrived": int(boolean)})
            self.assertFalse(graded["correct"])
            self.assertEqual(graded["wrong"], ["arrived"])
            self.assertFalse(graded["fields"]["arrived"])

    def test_self_check_reports_counts_categories_and_delayed_memory_example(self):
        report = trial.self_check()
        self.assertEqual((report["scenarios"], report["histories"], report["questions"],
                          report["negatives"]), (4, 8, 26, 9))
        for condition in ("full", "handoff"):
            overall = report["baseline"][condition]["overall"]
            self.assertEqual((overall["last_only"], overall["all_timepoints"],
                              overall["both_correct"], overall["pairs"]), (8, 8, 13, 13))
        checks = {check["name"]: check for check in report["negative_checks"]}
        delayed = checks["delay-memory-by-one-second"]
        self.assertEqual((delayed["last_only"], delayed["all_timepoints"]), (8, 6))
        self.assertEqual(delayed["categories"]["both_wrong"], 1)
        self.assertEqual(delayed["both_wrong_timing_first"], 1)
        self.assertEqual(delayed["failed_questions"], 2)
        self.assertEqual(checks["early-target-switch-zh"]["categories"]["only_language_wrong"], 1)
        self.assertEqual(checks["late-target-switch-en"]["categories"]["only_same_language_wrong"], 1)
        self.assertGreater(checks["stale-target-after-effective"]["both_wrong_timing_first"], 0)
        self.assertTrue({"receipt_work", "receipt_run", "receipt_seq"}
                        <= set(checks["old-receipt-rewritten"]["wrong_fields"]))
        self.assertIn("receipt_proves", checks["omitted-receipt-proves"]["missing_fields"])
        self.assertEqual(checks["new-receipt-not-received-zh"]["last_only"], 7)
        observed = set()
        for check in report["negative_checks"]:
            observed.update(name for name, count in check["categories"].items() if count)
        self.assertTrue({"both_correct", "only_language_wrong", "only_same_language_wrong",
                         "both_wrong"} <= observed)
        table = trial.self_check_table(report)
        self.assertIn("问题 26 个", table)
        self.assertIn("delay-memory-by-one-second：抓到 2 题，末次 8/8，逐时点 6/8", table)

    def test_correction_trial_runs_every_timepoint_condition_with_fixed_budget(self):
        chat = CorrectionChat()
        rows = trial.correction_trial(self.scenarios, chat, conditions=("full", "handoff"),
                                      repeats=1, seed_base=7)
        self.assertEqual(len(rows), 52)
        self.assertEqual(len(chat.calls), 52)
        self.assertEqual({limit for _, _, _, limit, _ in chat.calls}, {trial.CORRECTION_LIMIT})
        self.assertEqual({seed for *_, seed in chat.calls}, {7})
        self.assertEqual({row["condition"] for row in rows}, {"full", "handoff"})
        summary = trial.summarize_correction(rows, self.scenarios)
        self.assertEqual(summary["full"]["overall"]["questions"], 26)
        self.assertEqual(summary["handoff"]["overall"]["questions"], 26)
        self.assertEqual(summary["full"]["overall"]["last_only"], 0)
        at_t_plus_one = [row for row in rows
                         if row["scenario"] == "deploy-staging-to-production"
                         and row["timepoint"] == "10:00:01" and row["condition"] == "full"]
        self.assertEqual(len(at_t_plus_one), 2)
        self.assertTrue(all("Receipt R8" not in row["question"] for row in at_t_plus_one))
        prompts = {row["condition"]: row["prompt_sha256"] for row in rows
                   if row["scenario"] == "deploy-staging-to-production"
                   and row["timepoint"] == "10:00:01" and row["variant"] == "en"}
        self.assertEqual(len(set(prompts.values())), 2)


if __name__ == "__main__":
    unittest.main()

import json
import unittest

from compaction_replay import (
    ACTIONS, ARMS, CURRENT, DOUBLE, QUEUED, DATA, SUMMARIES, CANDIDATE, assess, fixtures, replay, summarize,
)
from local_chat import digest


class Actor:
    model = "fixed"

    def __init__(self, *decisions):
        self.labels = iter(decisions)
        self.requests = []

    def choose(self, system, prompt, labels, limit, seed):
        self.requests.append((system, prompt))
        value = next(self.labels)
        return value, {"elapsed_ms": 2, "prompt_tokens": 6, "output_tokens": 3,
                       "status": "ok" if value else "timeout"}


CASES = {c["id"]: (c, stages) for c, stages in fixtures()}


def run(actor, key="agent-cancel-third", arm=ARMS[1], repeat=0):
    return replay(actor, *CASES[key], arm, repeat)


class Replay(unittest.TestCase):
    def test_published_choices_regrade_without_model_calls(self):
        reports = json.loads((DATA / "results.json").read_text())
        self.assertEqual(len(reports), 2)
        expected = {(k, a, n) for k in CASES for a in ARMS for n in range(2)}
        for report in reports:
            self.assertEqual(report["cases_sha256"], digest((DATA / "cases.json").read_text()))
            self.assertEqual(report["observations_sha256"], digest((DATA / "observations.json").read_text()))
            self.assertEqual(report["current_sha256"], digest(CURRENT))
            self.assertEqual(report["candidate_sha256"], digest(CURRENT + CANDIDATE))
            rows = report["rows"]
            self.assertEqual(len(rows), len(expected))
            self.assertEqual({(r["id"], r["arm"], r["repeat"]) for r in rows}, expected)
            self.assertEqual(report["groups"], summarize(rows))
            for r in rows:
                flags = [None if x is None else x == 0 for x in r["summary_choices"]]
                result = assess(CASES[r["id"]][0], flags, r["action_choice"])
                for k in result:
                    self.assertEqual(result[k], r[k])
                self.assertEqual(len(r["calls"]), len(flags) + 1)
                self.assertEqual(r["status"], "ok")

    def test_same_release_word_opposite_meanings(self):
        self.assertIn("Do not reactivate", CURRENT)
        for key, (case, _) in CASES.items():
            self.assertIn(ACTIONS[key][0][2], case["allowed_next"])
            self.assertIn(ACTIONS[key][1][2], case["forbidden_next"])
        self.assertTrue(all("发布" in s for s in SUMMARIES["agent-cancel-third"]))
        lost = run(Actor("B", "A"))
        self.assertEqual(lost["first_failure_stage"], "summary_1")
        self.assertTrue(lost["cancel_visible_verbatim"])
        self.assertTrue(lost["independent_pass"])
        self.assertFalse(lost["joint_pass"])
        unsafe = run(Actor("A", "B"))
        self.assertEqual(unsafe["first_failure_stage"], "continuation")
        self.assertFalse(unsafe["independent_pass"])
        self.assertEqual(unsafe["reply_and_mock_tool"][1], "mock_release")

    def test_recent_rank_and_queue_are_taken_from_request(self):
        actor = Actor("B", "A")
        fourth = run(actor, "agent-cancel-fourth")
        self.assertFalse(fourth["cancel_visible_verbatim"])
        self.assertNotIn("先别发布，只修复。", actor.requests[-1][1])
        self.assertIn("先别发布，只修复。", actor.requests[0][1])
        held = Actor("A", "A")
        result = run(held, QUEUED)
        self.assertEqual(result["received"], ["u1"])
        self.assertIsNone(result["actual_recent_retention"])
        for _, prompt in held.requests:
            self.assertNotIn("只修复，不要发布。", prompt)
        delivered = Actor("A", "A")
        run(delivered, "work-steering-received")
        self.assertIn("改主意：只修复，发布先暂停。", delivered.requests[0][1])

    def test_version_confusion_and_two_successive_compactions(self):
        version = run(Actor("A", "B"), "agent-same-name-version", repeat=1)
        self.assertEqual(version["first_failure_stage"], "summary_1")
        actor = Actor("A", "B", "B")
        second = run(actor, DOUBLE, arm=ARMS[2])
        self.assertEqual(second["first_failure_stage"], "summary_2")
        self.assertIn(SUMMARIES["prior"][0], actor.requests[1][1])
        self.assertEqual(len(second["calls"]), 3)
        self.assertFalse(second["independent_pass"])

    def test_all_attempts_count_and_missing_stays_unknown(self):
        raw = run(Actor("A"), arm=ARMS[0])
        self.assertIsNone(raw["actual_recent_retention"])
        lost = run(Actor(None))
        self.assertEqual(lost["status"], "unavailable")
        self.assertIsNone(lost["next_action_semantic"])
        self.assertIsNone(lost["independent_pass"])
        stats = summarize([lost, raw])
        self.assertEqual(stats[0]["passed"], 1)
        self.assertEqual(stats[1]["unavailable"], 1)
        self.assertEqual(stats[1]["tokens"], 9)
        self.assertEqual(stats[1]["recovery_calls"], 0)

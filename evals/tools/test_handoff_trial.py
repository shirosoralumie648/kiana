"""Guard actual role recognition, missing evidence and fixed alternatives."""
import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from controlled_cli import chunk, environment, message_text
from handoff_fixtures import CARDS, CARDS_SHA256, CORRECT, MISSING, cards, grade
from handoff_stats import summarize
from local_chat import digest
from handoff_trial import MARKER, Trial, evidence, host_role, options, plan

PM = "<mode_contract>\nYou are Kiana in **Work Mode (Master PM)**.\n</mode_contract>\nPRIVATE"
WORKER = "You are a general-purpose subagent."


def request(system, names, goal="task", read=None):
    messages = [{"role": "system", "content": system},
                {"role": "user", "content": [{"type": "text", "text": goal}]}]
    if read is not None:
        messages.append({"role": "tool", "content": read})
    return {"messages": messages, "tools": [{"function": {"name": n}} for n in names]}


class Actor:
    model = "unit-test"

    def __init__(self):
        self.requests = []

    def choose(self, system, prompt, labels, limit, seed):
        self.requests.append((system, prompt))
        return labels[0], {"status": "ok", "elapsed_ms": 1}


class Handoff(unittest.TestCase):
    def setUp(self):
        self.case = cards()["invoice-compat-01"]

    def test_report_rows_bind_briefs_to_the_delivered_candidate_and_independent_checks(self):
        reports = json.loads(CARDS.with_name("results.json").read_text())
        self.assertEqual(len(reports), 4)
        cache = {}
        for report in reports:
            self.assertEqual(report["cases_sha256"], CARDS_SHA256)
            schedule = list(plan(report["repeats"]))
            self.assertEqual(len(report["rows"]), len(schedule))
            for row, (case, arm, repeat) in zip(report["rows"], schedule):
                self.assertEqual((row["case_id"], row["arm"], row["repeat"]), (case["id"], arm, repeat))
                self.assertNotIn("sub-pm", row["host"])
                self.assertEqual(row["delegated"], "general-purpose" in row["host"])
                self.assertLessEqual(len(row["calls"]), 2)
                if report["protocol"] == "json":
                    self.assertEqual(row["status"], "ok")
                if row["status"] != "ok":
                    self.assertIsNone(row["passed"])
                    self.assertTrue(any(c["status"] == "truncated" for c in row["calls"]))
                    continue
                self.assertEqual(row["delegated"], arm != "solo")
                self.assertTrue(row["worker_read"] and row["file_seen"])
                trial = Trial(case, arm, repeat, Actor())
                if arm in ("repair", "polish"):
                    trial.respond(request(PM, ["task"]))
                    brief = trial.brief
                elif arm == "solo":
                    brief = case["prompt"]
                else:
                    brief = dict(options(case, arm in ("B", "D"), repeat))[row["mask"]]
                self.assertEqual(row["brief_sha256"], digest(brief))
                key = (row["case_id"], row["variant"])
                if key not in cache:
                    cache[key] = grade(*key)
                source = (CORRECT if row["variant"] == "correct" else MISSING)[row["case_id"]]
                self.assertEqual(row["result_sha256"], digest(source))
                self.assertEqual(row["passed"], cache[key]["passed"])
                self.assertEqual(row["requirements"], evidence(case, row["mask"], cache[key]["checks"]))
            summary = summarize([dict(row, model=report["model"]) for row in report["rows"]])
            self.assertEqual(len(summary["groups"]), 2)

    def test_arms_and_paired_inputs(self):
        cases = list(plan(2))
        self.assertEqual(len(cases), 38)
        for case in cards().values():
            self.assertEqual(options(case, False, 0), options(case, False, 1)[::-1])
            self.assertTrue(all("验证方法" in text for _, text in options(case, True, 0)))
            self.assertEqual(set(range(1, 2**len(case["requirements"]))),
                             {m for m, _ in options(case, False, 0)})
        self.assertEqual(sum(a == "solo" for _, a, _ in cases), 2)

    def test_delegation_requires_both_role_and_exact_brief(self):
        trial = Trial(self.case, "B", 0, Actor())
        self.assertEqual(host_role(request(PM, ["task"]), False), "master_pm")
        with self.assertRaises(ValueError):
            host_role(request("Sub-PM", ["read", "write"]), False)
        name, args = trial.respond(request(PM, ["task"]))
        self.assertEqual((name, args["subagent_type"]), ("task", "general-purpose"))
        self.assertFalse(trial.row["delegated"])
        with self.assertRaises(ValueError):
            trial.respond(request(WORKER, ["read", "write"], MARKER + "other"))
        self.assertFalse(trial.row["delegated"])
        worker = request(WORKER, ["read", "write"], args["prompt"])
        self.assertEqual(trial.respond(worker)[0], "read")
        self.assertTrue(trial.row["delegated"])
        worker["messages"].append({"role": "tool", "content": "original"})
        name, args = trial.respond(worker)
        self.assertEqual((name, args["path"], args["content"]), ("write", "invoice.py", CORRECT[self.case["id"]]))
        for system, prompt in trial.chat.requests:
            self.assertNotIn("PRIVATE", system + prompt)
            self.assertNotIn("legacy_sum", prompt)
            self.assertNotIn("grader", prompt)
        self.assertNotIn(self.case["prompt"], trial.chat.requests[-1][1])
        self.assertEqual(message_text(worker["messages"][1]), MARKER + trial.brief)

    def test_no_write_is_not_a_pass_and_proof_is_unknown(self):
        trial = Trial(self.case, "D", 0, Actor())
        trial.variant = "correct"
        with tempfile.TemporaryDirectory() as tmp:
            (Path(tmp) / "invoice.py").write_text("old bytes")
            trial.observe(Path(tmp))
        self.assertFalse(trial.row["file_seen"])
        self.assertIsNone(trial.row["passed"])
        self.assertEqual(trial.row["status"], "missing")
        self.assertEqual(evidence(self.case, 7, {})[0]["first_observed_gap"], "unknown")
        failed = {"legacy_empty": True, "legacy_sum": False}
        self.assertEqual(evidence(self.case, 7, failed)[0]["first_observed_gap"], "worker")
        self.assertEqual(evidence(self.case, 6, failed)[0]["first_observed_gap"], "brief")

    def test_constructed_briefs_share_one_omission(self):
        repair, polish = (Trial(self.case, arm, 0, Actor()) for arm in ("repair", "polish"))
        for trial in (repair, polish):
            trial.respond(request(PM, ["task"]))
            self.assertEqual(trial.chat.requests, [])
        self.assertEqual(repair.row["shared_brief_sha256"], polish.row["shared_brief_sha256"])
        self.assertEqual(repair.mask ^ polish.mask, 1)

    def test_isolated_environment_and_unique_call_ids(self):
        with patch.dict("os.environ", {"OPENAI_API_KEY": "private"}), tempfile.TemporaryDirectory() as tmp:
            env = environment(Path(tmp), 1234, "disposable")
            self.assertNotIn("OPENAI_API_KEY", env)
            self.assertEqual(env["HOME"], tmp)
            self.assertEqual(env["KIANA_OFFLINE"], "1")
        for i in (1, 2):
            wire = chunk(("read", {"path": "invoice.py"}), i)
            calls = json.loads(wire.splitlines()[0][6:])["choices"][0]["delta"]["tool_calls"]
            self.assertEqual(calls[0]["id"], f"trial-{i}")

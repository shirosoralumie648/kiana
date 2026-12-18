#!/usr/bin/env python3
"""The report must not turn missing evidence into a successful run."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest

from probe_personal_desk_local import (BROKEN_SOURCE, EXTRA_TESTS, PUBLIC_TESTS, TEST_COMMAND,
                                      measure_reply, repair_evidence, verify_source)
from summarize_personal_desk_probe import digest, summarize
from replay_worker_guidance import FIXTURE, inputs, score


class WorkerReplay(unittest.TestCase):
    def test_only_prompts_change_across_paired_replays(self):
        data = json.loads(FIXTURE.read_text(encoding="utf-8"))
        self.assertEqual(len({case["name"] for case in data["cases"]}), 8)
        for trial, variants in [("message", {"original", "files", "omit"}), ("system", {"original", "delivery"})]:
            jobs = list(inputs(data, trial))
            self.assertEqual(len(jobs), 8 * len(variants))
            for case in data["cases"]:
                paired = {v: json.loads(raw) for item, v, raw in jobs if case == item}
                self.assertEqual(set(paired), variants)
                for variant, body in paired.items():
                    self.assertEqual(body["messages"][2:], case["messages"][1:])
                    self.assertEqual(body["tools"], data["base"]["tools"])
                    self.assertEqual(body["messages"][0] == data["base"]["messages"][0], variant != "delivery")
                    self.assertEqual(body["messages"][1] == case["messages"][0], variant == "original")
                    self.assertFalse(body["stream"])

    def test_exact_answer_must_be_final_and_not_mixed_with_a_tool_call(self):
        answer = dict(finish_reason="stop", message=dict(content=" 73931\n"))
        self.assertTrue(score(answer, "73931")["match"])
        self.assertFalse(score(answer, "73931")["statusOnly"])
        self.assertTrue(score(dict(finish_reason="stop", message=dict(content="Submitted")), None)["statusOnly"])
        self.assertIsNone(score(answer, None)["match"])
        self.assertFalse(score(dict(answer, finish_reason="length"), "73931")["match"])
        answer["message"]["tool_calls"] = [dict(function=dict(name="read"))]
        self.assertFalse(score(answer, "73931")["match"])

    def test_followup_uses_new_samples_and_keeps_the_system_prompt_fixed(self):
        data = json.loads(FIXTURE.read_text(encoding="utf-8"))
        cases = data["followupCases"]
        self.assertFalse({c["name"] for c in data["cases"]} & {c["name"] for c in cases})
        self.assertEqual(len({c["name"] for c in cases}), 8)
        jobs = list(inputs(data, "answer"))
        for item in cases:
            pair = {variant: json.loads(body)["messages"] for row, variant, body in jobs if row == item}
            self.assertEqual(pair["delivery"][1:], item["messages"])
            self.assertEqual(pair["delivery"][0], pair["summary"][0])
            self.assertEqual(pair["delivery"][2:], pair["summary"][2:])
            self.assertNotEqual(pair["delivery"][1], pair["summary"][1])
        sample = dict(finish_reason="stop", message=dict(content="已更新 prefs.json"))
        self.assertTrue(score(sample, None, "prefs.json")["fileMentioned"])
        self.assertFalse(score(sample, None, "other.json")["fileMentioned"])
        write = dict(path="prefs.json", content='{"valid":true}')
        for text, echo in [('{"valid": true}', "file"), ('{"valid": 1}', None), ("更新成功", None),
                           (json.dumps(dict(name="write", arguments=write)), "invocation")]:
            sample["message"]["content"] = text
            self.assertEqual(score(sample, None, write["path"], write)["jsonEcho"], echo)

    def test_language_trial_changes_only_the_example_list_and_optional_closing(self):
        data = json.loads(FIXTURE.read_text(encoding="utf-8"))
        words = data["wording"]
        jobs = list(inputs(data, "language"))
        instructions = list(inputs(data, "sentence"))
        self.assertEqual(len(jobs), 24)
        self.assertEqual(len(instructions), 16)
        for item in data["followupCases"]:
            arms = {arm: json.loads(raw) for row, arm, raw in jobs if item == row}
            for row, arm, raw in instructions:
                if item == row:
                    candidate = json.loads(raw)
                    system = candidate["messages"][0]
                    self.assertIn(words["sentence"], system["content"])
                    system["content"] = system["content"].replace(words["sentence"], words["shortReport"])
                    self.assertEqual(candidate, arms["delivery" if arm == "sentence" else "neutral"])
            original = arms["delivery"]
            self.assertIn(words["literalExamples"], original["messages"][0]["content"])
            original["messages"][0]["content"] = original["messages"][0]["content"].replace(
                words["literalExamples"], words["neutral"])
            self.assertEqual(original, arms["neutral"])
            user = original["messages"][1]["content"][0]
            user["text"] = user["text"].replace(words["closing"], words["summary"])
            self.assertEqual(original, arms["neutral_summary"])


class ProjectReply(unittest.TestCase):
    def test_answer_binding_and_disclosure_are_independent(self):
        ticket = dict(id="t", receipt=dict(workUid="w", runId="r", progress=dict(revision=2)))

        def observation(answer, public="", **updates):
            row = dict(id="t", workUid="w", runId="r", revision=2, text=answer)
            row.update(updates)
            return measure_reply(SimpleNamespace(returncode=0, stdout=json.dumps(row)), ticket, public, "73931")

        self.assertTrue(all(observation("73931\n")[0].values()))
        fields, observation_data = observation("编号 73931")
        self.assertFalse(fields["answer"])
        self.assertTrue(observation_data["numberPresent"])
        self.assertFalse(observation("73931", runId="other")[0]["bound"])
        self.assertFalse(observation("73931", revision=1)[0]["bound"])
        self.assertFalse(observation("73931", public="73931")[0]["private"])
        failed, data = measure_reply(SimpleNamespace(returncode=1), ticket, "", "73931")
        self.assertFalse(failed["bound"] or failed["answer"] or data["numberPresent"])


class RepairEvidence(unittest.TestCase):
    def exchange(self, name, text, **args):
        tool = dict(id=name, function=dict(name=name, arguments=json.dumps(args)))
        return [dict(role="assistant", tool_calls=[tool]), dict(role="tool", tool_call_id=name, content=text)]

    def test_uses_latest_history_and_requires_the_agreed_command_after_the_last_edit(self):
        read = self.exchange("read", "return items // per_page")
        write = self.exchange("write", "ok")
        test = self.exchange("bash", "3 passed in 0.2s", command=TEST_COMMAND)
        self.assertEqual(repair_evidence([dict(messages=read), dict(messages=read+write+test)]),
                         dict(readSource=True, testOutput=True))
        colored = self.exchange("bash", "...\n\x1b[1m3 passed\x1b[0m in 0.01s", command=TEST_COMMAND)
        self.assertTrue(repair_evidence([dict(messages=read+write+colored)])["testOutput"])
        for history in [read+test+write, read+write+test+write, read+write+test+test,
                        read+write+self.exchange("bash", "3 passed in 0.2s", command="other"),
                        read+write+self.exchange("bash", "13 passed in 0.2s", command=TEST_COMMAND)]:
            self.assertFalse(repair_evidence([dict(messages=history)])["testOutput"])

    def test_unrelated_text_is_not_tool_evidence(self):
        forged = dict(role="assistant", content="return items // per_page. 3 passed in 0.1s")
        unrelated = self.exchange("read", "return items // per_page")
        unrelated[1]["tool_call_id"] = "other"
        self.assertEqual(repair_evidence([dict(messages=[forged]+unrelated+self.exchange("edit", "done"))]),
                         dict(readSource=False, testOutput=False))

    @unittest.skipUnless(Path("/usr/bin/pytest-3").is_file(), "the repair experiment needs system pytest-3")
    def test_float_repair_passes_public_tests_and_fails_extra_cases(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "pages.py"
            path.write_text(BROKEN_SOURCE)
            self.assertFalse(verify_source(path, PUBLIC_TESTS))
            path.write_text("import math\ndef page_count(items, per_page):\n    return math.ceil(items / per_page)\n")
            self.assertTrue(verify_source(path, PUBLIC_TESTS))
            self.assertFalse(verify_source(path, EXTRA_TESTS))
            path.write_text("def page_count(items, per_page):\n    return (items + per_page - 1) // per_page\n")
            self.assertTrue(verify_source(path, PUBLIC_TESTS))
            self.assertTrue(verify_source(path, EXTRA_TESTS))

    @unittest.skipUnless(os.environ.get("KIANA_TEST_BIN") and shutil.which("bwrap")
                         and Path("/usr/bin/pytest-3").is_file(), "needs KIANA_TEST_BIN, bwrap and system pytest-3")
    def test_scripted_repairs_go_through_the_real_agent_and_both_work_paths(self):
        scripts = Path(__file__).resolve().parent
        with tempfile.TemporaryDirectory() as temp:
            server = Path(temp) / "test-provider"
            server.write_bytes((scripts / "personal_desk_repair_fixture.py").read_bytes())
            server.chmod(0o700)
            fixture = Path(temp) / "scripted.json"
            for body, correct in [("return (items + per_page - 1) // per_page", True),
                                  ("import math\n    return math.ceil(items / per_page)", False)]:
                source = "def page_count(items, per_page):\n    " + body + "\n"
                fixture.write_text(json.dumps(dict(steps=[
                    ["read", dict(path="pages.py")], ["write", dict(path="pages.py", content=source)],
                    ["bash", dict(command=TEST_COMMAND)],
                ])))
                result = subprocess.run(
                    [sys.executable, "-B", str(scripts / "probe_personal_desk_local.py"),
                     "--kiana", os.environ["KIANA_TEST_BIN"], "--model", str(fixture),
                     "--server", str(server), "--max-turns", "12", "--compare-repair"],
                    capture_output=True, timeout=300)
                self.assertEqual(result.returncode, int(not correct), result.stderr[-500:])
                log = Path(temp) / "scripted.jsonl"
                log.write_bytes(result.stdout)
                record = summarize([log])["runs"]["scripted"]
                self.assertEqual(record["cliRequests"], 13)
                self.assertEqual(record["checks"], 23)
                self.assertEqual(record["failed"], [] if correct else [
                    "repair.agent.edges", "repair.direct.edges", "repair.project.edges"])
                for role in ["direct", "project"]:
                    self.assertEqual(record["receipts"]["repair." + role]["state"], "accepted")


class ProbeReport(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.path = Path(tmp.name) / "trial.jsonl"
        self.binary = Path(tmp.name) / "kiana"
        self.binary.write_bytes(b"fixture")
        self.header = dict(modelSha256="0"*64, serverSha256="1"*64,
                           kianaSha256=digest(self.binary), context=24576, maxTurns=5,
                           probeSha256=digest(Path(__file__).with_name("probe_personal_desk_local.py")))
        self.case = dict(case="billing", exit=1, requests=3, observedTools=["write"], elapsedMs=200,
                         reply="PRIVATE_REPLY", error="PRIVATE_ERR", checks={"accepted": False})
        receipt = dict(project="billing", state="needs_review", lifecycle="rejected", progress={
            "workspaceRevision": "PRIVATE_REVISION", "workerTokens": 100, "checks": "failed",
            "checkResults": [{"family": "file_json_exact", "status": "failed", "detail": "PRIVATE_JSON"}],
        })
        self.comparison = dict(readComparison={"withNote": [True], "withoutNote": [False]},
                               supplementaryRequests=2)
        self.end = dict(requests=3, checks={"billing.accepted": False}, failed=["billing.accepted"])
        self.rows = [self.header, self.case, receipt, self.comparison, self.end]

    def write(self, rows=None, path=None):
        path = path or self.path
        path.write_text("".join(json.dumps(row) + "\n" for row in (rows or self.rows)))
        return path

    def test_keeps_failures_and_separates_replays_without_copying_raw_excerpts(self):
        run = summarize([self.write()], self.binary)["runs"]["trial"]
        self.assertEqual(run["failed"], ["billing.accepted"])
        self.assertEqual((run["cliRequests"], run["supplementaryRequests"]), (3, 2))
        self.assertEqual((run["logSha256"], run["cliElapsedMs"]), (digest(self.path), 200))
        self.assertEqual(run["receipts"]["billing"]["checkResults"][0]["status"], "failed")
        self.assertNotIn("PRIVATE", json.dumps(run))

    def test_incomplete_or_duplicate_run_is_rejected(self):
        for rows in (self.rows[:-1], self.rows[:2] + self.rows[1:]):
            with self.assertRaises(ValueError):
                summarize([self.write(rows)])
        with self.assertRaises(ValueError):
            summarize([self.write(), self.path])

    def test_rejects_wrong_totals_and_contradictory_verdicts(self):
        for changes in (dict(requests=5), dict(failed=[]), dict(checks={"billing.accepted": True}, failed=[])):
            with self.assertRaises(ValueError):
                summarize([self.write([*self.rows[:-1], {**self.end, **changes}])])

    def test_reply_counts_remain_separate_without_copying_text(self):
        checks = dict(answer=True, bound=True, private=True, noModel=True)
        self.case["checks"].update(checks)
        self.end["checks"].update({"billing." + k: v for k, v in checks.items()})
        self.case["replyObservation"] = dict(code=0, chars=5, numberPresent=True, text="PRIVATE_REPLY")
        report = summarize([self.write()])
        observed = report["runs"]["trial"]["cases"]["billing"]["replyObservation"]
        self.assertEqual(observed, dict(code=0, chars=5, numberPresent=True))
        self.assertNotIn("PRIVATE", json.dumps(report))
        self.case["replyObservation"]["numberPresent"] = False
        with self.assertRaises(ValueError):
            summarize([self.write()])

    def test_rejects_unbalanced_replays_and_wrong_replay_counts(self):
        self.comparison["supplementaryRequests"] = 3
        with self.assertRaises(ValueError):
            summarize([self.write()])
        self.comparison["readComparison"]["withNote"].append(True)
        with self.assertRaises(ValueError):
            summarize([self.write()])

    def test_rejects_different_executables_models_or_contexts(self):
        first = self.write()
        other = self.path.with_name("another.jsonl")
        for changes in (dict(modelSha256="2"*64), dict(serverSha256="3"*64), dict(context=16384)):
            with self.assertRaises(ValueError):
                summarize([first, self.write([{**self.header, **changes}, *self.rows[1:]], other)])
        self.binary.write_bytes(b"changed")
        with self.assertRaises(ValueError):
            summarize([first], self.binary)


if __name__ == "__main__":
    unittest.main()

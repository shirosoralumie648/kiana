"""Synthetic gateway and native artifacts exercise attribution, redaction and uncertainty."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
import uuid

import register
import native_work
import observation as obs
from arms import BASE_TOOLS, DELEGATE, DELEGATION_TOOLS, PLAIN


def save(path, obj):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(obj))


def lines(path, rows):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("".join(json.dumps(r) + "\n" for r in rows))


class ObservationTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.reg = register.read(register.HERE / "registration.json")
        self.cell = next(c for c in self.reg["ledger"]["trials"] if c["track"] == "engineering" and c["arm"] == DELEGATE)
        self.context = SimpleNamespace(data_root=self.root, native=native_work, registration=self.reg, trace_root=self.root / "traces")
        self.main = str(uuid.uuid4())
        self.secret = "AUTH_SECRET_DO_NOT_EXPOSE"
        self.select(self.cell)

    def select(self, cell):
        self.cell = cell
        self.tag = "kiana__" + cell["trial_id"]
        self.folder = self.root / self.reg["result_root"] / cell["result_dir"]
        self.trace = self.context.trace_root / self.tag
        self.home = self.folder / "actor/home"
        self.agent = self.home / ".kiana/agent"
        self.folder.mkdir(parents=True)
        self.trace.mkdir(parents=True)
        t = {"session_id": self.main, "product": "kiana", "channel": "main", "resumed": False,
             "work_id": None if cell["arm"] == PLAIN else 1}
        save(self.folder / "actor-outcome.json", {"turn": t})

    def transcript(self, sid, parent=None, choices=(), extra=()):
        p = self.agent / "sessions/ws" / (sid + ".jsonl")
        rec = [{"type": "session", "id": sid, "parentSession": parent, "cwd": self.secret}]
        if parent:
            rec.append({"type": "custom", "customType": "kiana.subagent.link",
                        "data": {"parentSessionId": parent, "childSessionId": sid}})
        for cid, name in choices:
            rec.extend([{"type": "message", "message": {"role": "assistant", "content": [
                {"type": "toolCall", "id": cid, "name": name, "arguments": {"secret": self.secret}}]}},
                {"type": "message", "message": {"role": "toolResult", "toolName": name, "toolCallId": cid,
                                                "content": self.secret}}])
        lines(p, rec + list(extra))
        return "/eval-home/" + p.relative_to(self.home).as_posix()

    def request(self, n, call=None, effort="high", count=False, tools=None):
        model = self.cell["model"]
        tools = BASE_TOOLS + (DELEGATION_TOOLS if self.cell["arm"] == DELEGATE else ()) if tools is None else tools
        req = {"model": model, "messages": [{"content": self.secret}], "tools": [
            {"name": name, "description": self.secret} for name in tools]}
        if effort is not None:
            req["output_config"] = {"effort": effort}
        resp = {} if count else {"model": model, "stop_reason": "tool_use" if call else "end_turn", "usage_status": "complete",
                                 "logical_tokens_observed": 13,
                                 "reported_usage": {"input_tokens": 9, "output_tokens": 4, "cache_read_input_tokens": 0,
                                                    "cache_creation_input_tokens": 0},
                                 "tool_calls": [{"id": call[0], "name": call[1], "input": self.secret}] if call else []}
        meta = {"trial_id": self.tag, "turn": n, "method": "POST", "path": "/v1/messages/count_tokens" if count else "/v1/messages",
                "status_code": 200, "duration_ms": 21, "timestamp_unix": 10 + n,
                "response_bytes": 99, "request_headers": {"authorization": self.secret}, "response_summary": resp}
        stem = self.trace / f"turn-{n:04d}"
        save(stem.with_suffix(".meta.json"), meta)
        save(stem.with_suffix(".req.json"), req)
        save(stem.with_suffix(".resp.summary.json"), resp)

    def source_ledger(self, children, intervals):
        loc = self.agent / "continuity/work" / self.main
        doc = {"works": {"1": {"runs": {}}}, "records": {}}
        for (sid, session_file), (start, end) in zip(children, intervals):
            rid = "run-" + str(uuid.uuid4())
            rec = {"runId": rid, "workId": "1", "parentSessionId": self.main, "request": {"prompt": self.secret},
                   "state": {"status": "terminal", "result": {"runId": rid, "workId": 1, "sessionFile": session_file,
                             "startedAtMs": start, "finishedAtMs": end, "terminal": {"output":self.secret}}}}
            doc["works"]["1"]["runs"][rid] = rec
        lines(loc / "main.jsonl", [{"format": 1, "type": "commit", "seq": 1,
                                    "writes": [{"type": "document.create", "record": {"id": 2}, "ordinal": 0}]}])
        lines(loc / "doc-2.jsonl", [{"format": 1, "type": "record", "seq": 1, "ordinal": 0,
              "payload": {"id": 2, "type": "document", "content": {"kind": "base", "value": doc}}}])

    def collect(self):
        out = obs.collect(self.cell, self.context, self.folder)
        self.assertNotIn(self.secret, json.dumps(out))
        return out

    def test_main_child_high_and_low_separated_count_request_and_provable_worker_overlap(self):
        self.transcript(self.main, choices=[("a", "task"), ("b", "task")], extra=[
                          {"type": "compaction", "summary": self.secret},
                          {"type": "custom", "customType": "kiana.work.context_checkpoint", "data": {"summary": self.secret}},
                          {"type": "custom", "customType": "kiana.work.focus", "data": {"workId": "1"}}])
        children = []
        for cid in ("c", "d"):
            sid = str(uuid.uuid4())
            children.append((sid, self.transcript(sid, self.main, choices=[(cid,"read")])))
        self.source_ledger(children, [(10, 22), (14, 27)])
        for n, call in enumerate([("a", "task"), ("b", "task"), ("c", "read"), ("d", "read")], 1):
            self.request(n, call, effort="high" if n < 3 else "low")
        self.request(5, count=True, effort=None)
        got = self.collect()
        self.assertEqual(got["protocol_status"], "verified")
        self.assertEqual(got["worker_peak"], 2)
        self.assertEqual(got["observed_compaction_count"], 2)
        self.assertEqual(len(got["child_sessions"]), 2)
        child = got["wiretap"]["requests"][2]
        self.assertEqual((child["session_role"], child["effort"], child["native_tool_results_observed"]), ("child", "low", ["read"]))
        self.assertEqual(got["wiretap"]["requests"][4]["kind"], "count_tokens")
        self.assertEqual(len(got["wiretap"]["artifacts"]), 15)
        self.assertEqual(got["wiretap"]["profile_review"]["generation"]["requests"], 4)

    def test_disabled_tool_wrong_main_effort_and_unknown_call_owner_do_not_merge(self):
        cell = next(c for c in self.reg["ledger"]["trials"] if c["track"] == "engineering" and c["arm"] == PLAIN)
        self.select(cell)
        self.transcript(self.main, choices=[("a", "task")])
        self.request(1, ("a", "task"), effort="low", tools=("read", "task", self.secret))
        self.request(2, effort="high", tools=("read",))
        got = self.collect()
        self.assertEqual(got["protocol_status"], "deviation")
        self.assertIn("main_effort_mismatch", got["protocol_deviations"])
        self.assertIn("native_delegation_offered_or_called_while_disabled", got["protocol_deviations"])
        self.assertIn("generation_session_unattributed", got["unknowns"])
        self.assertIsNone(got["worker_peak"])
        self.assertIsNone(got["wiretap"]["requests"][1]["session_role"])

    def test_unfinished_worker_or_missing_evidence_stays_unknown(self):
        self.transcript(self.main, choices=[("a", "task")])
        sid = str(uuid.uuid4())
        child = self.transcript(sid, self.main)
        self.source_ledger([(sid, child)], [(10, None)])
        self.request(1, ("a", "task"))
        got = self.collect()
        self.assertEqual(got["protocol_status"], "verified")
        self.assertIn("worker_interval_coverage_incomplete", got["descriptive_unknowns"])
        self.assertIsNone(got["worker_peak"])
        self.assertIsNone(got["complete_interval_peak"])
        self.assertIsNone(got["worker_runs"][0]["finished_at_ms"])
        (self.folder / "actor-outcome.json").unlink()
        got = self.collect()
        self.assertIn("main_session_evidence_incomplete", got["unknowns"])

    def test_links_do_not_leak_and_invalid_trace_preserves_raw_digest(self):
        unsafe = self.root / "external"
        unsafe.write_text(self.secret)
        self.transcript(self.main)
        (self.agent/"sessions/ws/ignored.jsonl").symlink_to(unsafe)
        (self.trace/"turn-0001.req.json").symlink_to(unsafe)
        got = self.collect()
        self.assertIn("unsafe_native_evidence", got["unknowns"])
        self.assertIn("unsafe_wiretap_artifact", got["unknowns"])
        self.assertIsNone(got["worker_peak"])
        (self.trace/"turn-0001.req.json").unlink()
        self.request(1, ("a","read"))
        meta = self.trace / "turn-0001.meta.json"
        obj = json.loads(meta.read_bytes())
        obj["trial_id"] = self.secret
        save(meta, obj)
        got = self.collect()
        self.assertIn("unusable_wiretap_or_catalog", got["unknowns"])
        self.assertEqual(len(got["wiretap"]["artifacts"]), 3)

    def test_tool_free_terminal_requires_exact_native_id_otherwise_attribution_unknown(self):
        self.transcript(self.main, extra=[{"type": "message", "message": {"role": "assistant",
            "model": self.cell["model"], "responseId": "message-6276", "content": []}}])
        self.request(1)
        p = self.trace / "turn-0001.meta.json"
        meta = json.loads(p.read_bytes())
        meta["response_headers"] = {"X-Request-Id": "different-http-request-id"}
        save(p, meta)
        got = self.collect()
        self.assertIsNone(got["wiretap"]["requests"][0]["session_id"])
        self.assertEqual(got["protocol_status"], "unverified")
        meta["response_summary"]["id"] = "message-6276"
        save(p, meta)
        got = self.collect()
        self.assertEqual(got["wiretap"]["requests"][0]["attribution"], "transcript_response_id")
        self.assertEqual(got["protocol_status"], "verified")
        self.assertEqual(got["worker_peak"], 0)

    def test_fork_header_alone_is_not_a_worker(self):
        self.transcript(self.main, choices=[("unique", "read")])
        sid = str(uuid.uuid4())
        lines(self.agent / "sessions/ws/fork.jsonl", [{"type":"session","id":sid,"parentSession":self.main}])
        self.request(1, ("unique", "read"))
        got = self.collect()
        self.assertEqual(got["child_sessions"], [])
        self.assertIn("unlinked_or_missing_native_session", got["protocol_unknowns"])


if __name__ == "__main__":
    unittest.main()

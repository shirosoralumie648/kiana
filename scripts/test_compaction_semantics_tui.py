#!/usr/bin/env python3
"""Record the user turns that actually reach isolated Agent and Work requests."""

import json
import os
import time
import unittest
from pathlib import Path

import test_agent_tui as agent
import test_chinese_compaction_tui as chinese
import test_work_feed_tui as work

ROOT = Path(__file__).resolve().parents[1]
DATA = ROOT / "evals/fixtures/compaction"
CASES = {c["id"]: c for c in json.loads((DATA / "cases.json").read_text())["cases"]}


def users(request):
    result = []
    for m in request["messages"]:
        if m["role"] != "user":
            continue
        content = m["content"]
        if isinstance(content, list):
            content = "".join(p.get("text", "") for p in content)
        result.append(content)
    return result


def snapshot(case, stages):
    # Exact IDs only. No provider request bodies, archive handles or local paths.
    record = {"id": case["id"], "stages": stages}
    if folder := os.environ.get("KIANA_TEST_COMPACTION_CAPTURE"):
        (Path(folder) / (case["id"] + ".json")).write_text(json.dumps(record, indent=2) + "\n")
    else:
        observed = json.loads((DATA / "observations.json").read_text())
        if observed[case["id"]] != record:
            raise AssertionError(f"changed compaction projection for {case['id']}: {record}")


class SummaryStub(agent.Model):
    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["content-length"])))
        self.server.requests.append(request)
        if chinese.summary_request(request):
            text = self.server.summary
            time.sleep(0.3)
        else:
            self.server.normal += 1
            # Neutral filler makes the cut fall inside the last assistant reply. Number the
            # lines: identical ones trip the loop guard, which fails the turn and pauses the queue.
            text = "".join(f"第{i}条记录。" for i in range(170)) + f"\nTURN_{self.server.normal}_END"
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        self.chunk({"role": "assistant", "content": text}, "stop")
        self.wfile.write(b"data: [DONE]\n\n")


class AgentProjection(agent.Terminal):
    def launch_agent(self):
        self.server.RequestHandlerClass = SummaryStub
        self.server.normal = 0
        path = self.root / "agent" / "settings.json"
        config = json.loads(path.read_text())
        config["compaction"] = {"keepRecentTokens": 192}
        path.write_text(json.dumps(config))
        super().launch_agent()

    def cancel_retention_trace(self, history, sent):
        # Use fixture labels only. Never dump provider bodies or real session IDs.
        files = list((self.root / "agent" / "sessions").rglob("*.jsonl"))
        if len(files) != 1:
            return f"session files={len(files)}, sent={sent}"
        records = [json.loads(line) for line in files[0].read_text().splitlines()]
        cuts = [r for r in records if r.get("type") == "compaction"]
        if len(cuts) != 1:
            return f"compactions={len(cuts)}, sent={sent}"
        cut = cuts[0]
        labels = {t["text"]: t["id"] for t in history}
        stored = {}
        start = cut.get("firstKeptEntryId")
        suffix = []
        in_suffix = False
        for entry in records:
            if entry is cut:
                break
            in_suffix = in_suffix or (start is not None and entry.get("id") == start)
            if entry.get("type") != "message" or entry["message"]["role"] != "user":
                continue
            (text,) = users({"messages": [entry["message"]]})
            stored[entry["id"]] = labels.get(text, f"other({len(text)} chars)")
            if in_suffix:
                suffix.append(stored[entry["id"]])
        ids = (cut.get("details") or {}).get("keptUserEntryIds", [])
        kept = [stored.get(key, "unknown") for key in reversed(ids)]
        # A kept user can also come from the ordinary suffix, independently of these IDs.
        return f"stored={list(stored.values())}, kept={kept}, suffix={suffix}, sent={sent}"

    def capture(self, case_id):
        case = CASES[case_id]
        history = case["history"]
        stages = []
        double = case.get("compaction_count") == 2
        for index, turn in enumerate(history):
            self.send(turn["text"], f"TURN_{self.server.normal + 1}_END")
            if index + 1 != len(history) and not (double and index == 1):
                continue
            tag = "SNAPSHOT_" + str(len(stages))
            fixture = case["annotations"][0]
            goal = fixture["prior_summary"] if double and not stages else fixture["summary"]
            self.server.summary = "TASK AS OF THIS BLOCK\n## Objective\n" + goal + "\n## Details\n" + tag
            self.send("/compact", "正在压缩上下文")
            self.expect("已压缩", timeout=24)
            summaries = [m for m in self.requests if chinese.summary_request(m)]
            self.assertTrue(summaries)
            raw = json.dumps(summaries[-1]["messages"], ensure_ascii=False)
            stages.append(
                {"input": [t["id"] for t in history if t["text"] in raw], "prior_summary": "SNAPSHOT_0" in raw}
            )
            if index + 1 == len(history):
                self.send("请建议下一步，不执行。", f"TURN_{self.server.normal + 1}_END")
        normal = [r for r in self.requests if not chinese.summary_request(r)]
        probes = ([normal[2]] if double else []) + [normal[-1]]
        for i, (stage, request) in enumerate(zip(stages, probes, strict=True)):
            self.assertIn("SNAPSHOT_" + str(i), json.dumps(request["messages"]))
            stage["retained"] = [t["id"] for t in history if t["text"] in users(request)]
            if double and i == 0:
                stage["retained"] = [key for key in stage["retained"] if key != history[2]["id"]]
        try:
            if "cancel_id" in case:
                self.assertEqual(case["cancel_id"] in stages[-1]["retained"], case["user_rank_from_end"] == 3)
            if double:
                self.assertTrue(stages[-1]["prior_summary"])
            snapshot(case, stages)
        except AssertionError as error:
            if "cancel_id" not in case:
                raise
            try:
                trace = self.cancel_retention_trace(history, stages[-1]["retained"])
            except (AttributeError, KeyError, OSError, TypeError, ValueError) as exc:
                trace = f"retention trace unavailable ({type(exc).__name__})"
            raise AssertionError(f"{error}\n{trace}") from error
        self.quit()

    def test_cancel_third(self):
        self.capture("agent-cancel-third")

    def test_cancel_fourth(self):
        self.capture("agent-cancel-fourth")

    def test_evidence_version(self):
        self.capture("agent-same-name-version")

    def test_repeated(self):
        self.capture("agent-double-compaction")


class WorkProjection(unittest.TestCase):
    setUp = work.WorkControls.setUp
    start = work.WorkControls.start
    press = work.WorkControls.press
    size = work.WorkControls.size
    key = work.WorkControls.key
    expect = work.WorkControls.expect
    terminate = work.WorkControls.terminate
    wait_for_request = work.WorkControls.wait_for_request
    quit = work.WorkControls.quit

    def test_steer_and_queue_capture_at_different_cuts(self):
        ready = CASES["work-steering-received"]
        held = CASES["work-steering-queued"]
        first, steer = [t["text"] for t in ready["history"]]
        queued = held["history"][1]["text"]
        self.key(first + "\r", "WAITING_FIRST")
        self.key(queued + "\t", "排队中")
        self.assertEqual(len(self.requests), 1)
        self.assertEqual(first, held["history"][0]["text"])
        self.assertIn(first, work.last_user_text(self.requests[0]))
        self.assertNotIn(queued, json.dumps(self.requests[0], ensure_ascii=False))
        snapshot(held, [{"received": ["u1"], "queued": ["u2"]}])
        self.key(steer + "\r", "已追加到本轮")
        self.server.release.set()
        self.wait_for_request(queued)
        turns = [work.last_user_text(r) for r in self.requests]
        i = next(i for i, t in enumerate(turns) if steer in t)
        self.assertLess(i, next(i for i, t in enumerate(turns) if queued in t))
        self.assertNotIn(queued, json.dumps(self.requests[i]["messages"], ensure_ascii=False))
        snapshot(ready, [{"received": ["u1", "u2"], "queued": []}])
        self.quit()


if __name__ == "__main__":
    unittest.main()

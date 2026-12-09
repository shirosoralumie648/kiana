"""Wire-format and production analyze-entry tests for request-level usage."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
from wiretap_proxy import TrialRecorder, parse_json_response, parse_sse_events


def as_json(data):
    return parse_json_response(json.dumps(data).encode())


def as_sse(events):
    return parse_sse_events("".join(f"data: {json.dumps(ev)}\n\n" for ev in events).encode())


class UsageTests(unittest.TestCase):
    def test_restarted_recorder_preserves_complete_and_interrupted_turns(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            trial = root / 'recorded'
            trial.mkdir()
            files = {'turn-0001.meta.json': 'complete', 'turn-0012.req.json': 'no response',
                     '.turn-0015.meta.json.123.tmp': 'interrupted write'}
            for name, content in files.items():
                (trial/name).write_text(content)
            first, second = TrialRecorder(root), TrialRecorder(root)
            self.assertEqual([r.next_turn('recorded')[1] for r in (first, second, first)], [16, 17, 18])
            self.assertEqual(TrialRecorder(root).next_turn('recorded')[1], 19)
            self.assertEqual({k:(trial/k).read_text() for k in files}, files)
            self.assertEqual(first.next_turn('another')[1], 1)

    def test_responses_non_stream_and_sse_match(self):
        data = {"object": "response", "status": "completed", "usage": {
            "input_tokens": 100, "input_tokens_details": {"cached_tokens": 70},
            "output_tokens": 35, "output_tokens_details": {"reasoning_tokens": 20},
            "total_tokens": 135,
        }}
        for parsed in (as_json(data), as_sse([{"type": "response.completed", "response": data}])):
            self.assertEqual(parsed["usage_status"], "complete")
            self.assertEqual(parsed["usage"]["input_tokens"], 30)
            self.assertEqual(parsed["usage"]["cache_read_tokens"], 70)
            self.assertEqual(parsed["usage"]["thinking_tokens"], 20)
            self.assertEqual(parsed["logical_tokens_observed"], 135)
            self.assertEqual(parsed["reported_usage"], data["usage"])

    def test_interrupted_messages_stream_keeps_start_usage(self):
        start = {"type": "message_start", "message": {"usage": {
            "input_tokens": 8, "cache_read_input_tokens": 4, "cache_creation_input_tokens": 2,
            "output_tokens": 1,
        }}}
        delta = {"type": "message_delta", "usage": {"output_tokens": 3}, "delta": {"stop_reason": "end_turn"}}
        partial = as_sse([start, {"type": "error"}])
        self.assertEqual((partial["usage_status"], partial["logical_tokens_observed"]), ("partial", 15))
        done = as_sse([start, delta, delta])
        self.assertEqual((done["usage_status"], done["logical_tokens_observed"]), ("complete", 17))

    def test_breakdown_unavailable_and_inconsistent_counters(self):
        raw = {"input_tokens": 17, "output_tokens": 6}
        parsed = as_json({"object": "response", "usage": raw})
        self.assertEqual(parsed["usage_status"], "complete")
        self.assertIsNone(parsed["usage"]["cache_read_tokens"])
        self.assertEqual(parsed["usage"]["unclassified_input_tokens"], 17)
        for bad in (
            {**raw, "input_tokens_details": {"cached_tokens": 40}},
            {**raw, "output_tokens_details": {"reasoning_tokens": 7}},
            {**raw, "total_tokens": 4},
        ):
            self.assertEqual(as_json({"object": "response", "usage": bad})["usage_status"], "partial")

    def test_partial_responses_usage_survives_sparse_updates(self):
        start = {"type": "response.created", "response": {"usage": {"input_tokens": 25}}}
        middle = {"type": "response.in_progress", "response": {
            "usage": {"output_tokens": 5, "input_tokens_details": {"cached_tokens": 15}}}}
        partial = as_sse([start, middle])
        self.assertEqual(partial["usage_status"], "partial")
        self.assertEqual(partial["logical_tokens_observed"], 30)
        self.assertEqual(partial["usage"]["input_tokens"], 10)
        end = {"type": "response.incomplete", "response": {"status": "incomplete", "usage": {"output_tokens": 12}}}
        self.assertEqual(as_sse([start, middle, end])["logical_tokens_observed"], 37)

    def test_chat_stream_and_json(self):
        raw = {"prompt_tokens": 90, "prompt_tokens_details": {"cached_tokens": 70},
               "completion_tokens": 30, "completion_tokens_details": {"reasoning_tokens": 22}}
        chunk = {"choices": [], "usage": raw}
        for parsed in (as_sse([chunk]), as_json(chunk)):
            self.assertEqual(parsed["logical_tokens_observed"], 120)
            self.assertEqual(parsed["usage"]["input_tokens"], 20)
            self.assertEqual(parsed["usage_status"], "complete")

    def test_missing_unknown_and_genuine_zero(self):
        for parsed in (as_json({"error": {"message": "broken"}}), as_json({"usage": {}}),
                       parse_json_response(b"invalid"), as_sse([{"type":"response.completed"}])):
            self.assertEqual(parsed["usage_status"], "missing")
        zero = as_json({"type": "message", "usage": {"input_tokens": 0, "output_tokens": 0}})
        self.assertEqual(zero["usage_status"], "complete")
        self.assertEqual(zero["logical_tokens_observed"], 0)
        total_only = as_json({"object": "response", "usage": {"total_tokens": 17}})
        self.assertEqual(total_only["usage_status"], "partial")
        self.assertEqual(total_only["logical_tokens_observed"], 17)

    def test_analyze_cli_coverage_legacy_and_orphan_request(self):
        script = Path(__file__).with_name("wiretap_proxy.py")
        complete = as_json({"type":"message","usage":{"input_tokens":10,"cache_read_input_tokens":20,
                                                      "cache_creation_input_tokens":10,"output_tokens":5}})
        partial = as_json({"type":"message","usage":{"input_tokens":6}})
        legacy = {"usage":{"input_tokens":14,"output_tokens":6,"thinking_tokens":5}}
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            def analyze():
                result = subprocess.check_output([sys.executable, script, "analyze", "--trial-dir", root])
                return json.loads(result)
            def capture(turn, summary):
                (root / f"turn-{turn:04d}.meta.json").write_text(json.dumps({"response_summary":summary}))
            capture(1, complete)
            summary = analyze()
            self.assertEqual(summary["totals"]["logical_tokens"], 45)
            self.assertEqual(summary["cache_hit_ratio"], 0.5)
            capture(2, partial)
            capture(3, legacy)
            (root / "turn-0004.req.json").write_text("{}")
            summary = analyze()
            self.assertEqual(summary["totals"]["logical_tokens_observed"], 71)
            self.assertIsNone(summary["totals"]["logical_tokens"])
            self.assertEqual(summary["usage_coverage"], {
                "complete":1, "partial":1, "legacy_unverified":1, "missing":1, "requests":4,
                "complete_fraction":0.25,
            })


if __name__ == "__main__":
    unittest.main()

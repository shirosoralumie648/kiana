"""Wire-format and production analyze-entry tests for request-level usage."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import unittest
import unittest.mock
import urllib.error
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

sys.path.insert(0, str(Path(__file__).resolve().parent))
import wiretap_proxy
from wiretap_proxy import (
    TrialRecorder,
    analyze_trial_dir,
    extract_prefix_parts,
    make_handler,
    parse_json_response,
    parse_sse_events,
    recompute_prefix_for_trial,
)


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


class PrefixAndAuthTests(unittest.TestCase):
    def _write_turn(self, root, num, req, with_summary=True):
        (root / f"turn-{num:04d}.req.json").write_text(json.dumps(req), encoding="utf-8")
        if with_summary:
            (root / f"turn-{num:04d}.meta.json").write_text(
                json.dumps({"status_code": 200, "response_summary": {}}), encoding="utf-8"
            )

    def test_cache_control_move_and_single_text_array_do_not_break_prefix(self):
        m1 = {"role": "user", "content": [{"type": "text", "text": "first", "cache_control": {"type": "ephemeral"}}]}
        m2 = {"role": "assistant", "content": [{"type": "text", "text": "second"}]}
        t1 = {
            "system": [{"type": "text", "text": "SYS", "cache_control": {"type": "ephemeral"}}],
            "tools": [{"name": "edit", "cache_control": {"type": "ephemeral"}}],
            "messages": [m1, m2],
        }
        # cache_control moved to last message, m1 & m2 written as plain strings, system as string
        t2 = {
            "system": "SYS",
            "tools": [{"name": "edit"}],
            "messages": [
                {"role": "user", "content": "first"},
                {"role": "assistant", "content": [{"type": "text", "text": "second", "cache_control": {"type": "ephemeral"}}]},
            ],
        }
        self.assertEqual(extract_prefix_parts(t1), extract_prefix_parts(t2))

        # OpenAI chat leading system message keeps content-block normalization too
        chat_sys1 = {"messages": [
            {"role": "system", "content": [{"type": "text", "text": "SYS", "cache_control": {"type": "ephemeral"}}]},
            {"role": "user", "content": "hi"},
        ]}
        chat_sys2 = {"messages": [
            {"role": "system", "content": "SYS"},
            {"role": "user", "content": "hi"},
        ]}
        self.assertEqual(extract_prefix_parts(chat_sys1), extract_prefix_parts(chat_sys2))

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self._write_turn(root, 1, t1)
            self._write_turn(root, 2, t2)
            summary = analyze_trial_dir(root)
            self.assertEqual(summary["kv_breaks"], [])
            self.assertEqual(summary["turns"][1]["prefix_status"], "prefix_preserved")

    def test_real_history_edits_and_order_changes_report_message_index(self):
        base_msgs = [
            {"role": "user", "content": [{"type": "text", "text": "a"}]},
            {"role": "assistant", "content": [{"type": "text", "text": "b"}, {"type": "text", "text": "c"}]},
            {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t1", "content": [{"type": "text", "text": "inner"}]}]},
        ]
        base = {"system": "SYS", "messages": base_msgs}
        # Nested array inside tool_result is preserved (not collapsed at message level)
        _, _, hashes0 = extract_prefix_parts(base)
        edited = json.loads(json.dumps(base))
        edited["messages"][1]["content"][0]["text"] = "MUTATED"
        _, _, hashes1 = extract_prefix_parts(edited)
        self.assertEqual(hashes0[0], hashes1[0])
        self.assertNotEqual(hashes0[1], hashes1[1])

        swapped = {"system": "SYS", "messages": [base_msgs[1], base_msgs[0], base_msgs[2]]}
        _, _, hashes_s = extract_prefix_parts(swapped)
        self.assertNotEqual(hashes0[0], hashes_s[0])

        # Multi-block array is not equivalent to a bare string of concatenated text
        multi = {"system": "SYS", "messages": [{"role": "assistant", "content": [{"type": "text", "text": "b"}, {"type": "text", "text": "c"}]}]}
        single = {"system": "SYS", "messages": [{"role": "assistant", "content": "bc"}]}
        self.assertNotEqual(extract_prefix_parts(multi), extract_prefix_parts(single))

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self._write_turn(root, 1, base)
            edited["messages"][0]["content"] = [{"type": "text", "text": "a", "cache_control": {"type": "ephemeral"}}]
            self._write_turn(root, 2, edited)
            summary = analyze_trial_dir(root)
            self.assertEqual(len(summary["kv_breaks"]), 1)
            brk = summary["kv_breaks"][0]
            self.assertEqual(brk["where"], "messages[1]")
            self.assertEqual(brk["first_diff_index"], 1)
            self.assertEqual(summary["turns"][1]["prefix_status"], "message_mutated_at_1")

    def test_responses_instructions_developer_and_input_are_tracked(self):
        r1 = {
            "instructions": [{"type": "input_text", "text": "You are Codex"}],
            "input": [
                {"role": "developer", "content": [{"type": "input_text", "text": "dev rules", "cache_control": {"type": "ephemeral"}}]},
                {"role": "user", "content": [{"type": "input_text", "text": "task"}]},
            ],
            "tools": [{"type": "function", "name": "shell", "cache_control": {"type": "ephemeral"}}],
        }
        # Same semantics: instructions plain string, developer plain string, single text array on user, cache_control moved
        r2 = {
            "instructions": "You are Codex",
            "input": [
                {"role": "developer", "content": "dev rules"},
                {"role": "user", "content": "task", "cache_control": {"type": "ephemeral"}},
            ],
            "tools": [{"type": "function", "name": "shell"}],
        }
        self.assertEqual(extract_prefix_parts(r1), extract_prefix_parts(r2))

        # Changing instructions breaks system
        changed_instr = json.loads(json.dumps(r2))
        changed_instr["instructions"] = "You are Codex v2"
        self.assertNotEqual(extract_prefix_parts(r2)[0], extract_prefix_parts(changed_instr)[0])

        # Changing a developer item mutates that input item, not the system instructions
        changed_dev = json.loads(json.dumps(r2))
        changed_dev["input"][0]["content"] = "other dev rules"
        self.assertEqual(extract_prefix_parts(r2)[0], extract_prefix_parts(changed_dev)[0])
        self.assertNotEqual(extract_prefix_parts(r2)[2][0], extract_prefix_parts(changed_dev)[2][0])
        self.assertEqual(extract_prefix_parts(r2)[2][1], extract_prefix_parts(changed_dev)[2][1])

        # Changing user input breaks message at index 1; developer stays at index 0
        changed_input = json.loads(json.dumps(r2))
        changed_input["input"][1]["content"] = "different task"
        self.assertEqual(extract_prefix_parts(r2)[:2], extract_prefix_parts(changed_input)[:2])
        self.assertEqual(extract_prefix_parts(r2)[2][0], extract_prefix_parts(changed_input)[2][0])
        self.assertNotEqual(extract_prefix_parts(r2)[2][1], extract_prefix_parts(changed_input)[2][1])
        # With three input items, mutating the third reports message index 2
        with_second = json.loads(json.dumps(r2))
        with_second["input"].append({"role": "assistant", "content": "reply"})
        with_second_mut = json.loads(json.dumps(with_second))
        with_second_mut["input"][2]["content"] = "reply mutated"
        self.assertEqual(len(extract_prefix_parts(with_second)[2]), 3)
        self.assertNotEqual(extract_prefix_parts(with_second)[2][2], extract_prefix_parts(with_second_mut)[2][2])

        # String input form
        str_input = {"instructions": "sys", "input": "hello"}
        self.assertEqual(len(extract_prefix_parts(str_input)[2]), 1)

        # Legacy OpenAI chat messages[0].role == "system" still works
        chat1 = {"messages": [{"role": "system", "content": "S1"}, {"role": "user", "content": "hi"}]}
        chat2 = {"messages": [{"role": "system", "content": "S2"}, {"role": "user", "content": "hi"}]}
        self.assertNotEqual(extract_prefix_parts(chat1)[0], extract_prefix_parts(chat2)[0])
        self.assertEqual(extract_prefix_parts(chat1)[2], extract_prefix_parts(chat2)[2])

        # Full trial analysis for Codex Responses requests: only instructions/input break reported
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self._write_turn(root, 1, r1)
            self._write_turn(root, 2, r2)
            self._write_turn(root, 3, changed_dev)
            changed_user = json.loads(json.dumps(changed_dev))
            changed_user["input"][1]["content"] = "new task"
            self._write_turn(root, 4, changed_user)
            summary = analyze_trial_dir(root)
            wheres = [b["where"] for b in summary["kv_breaks"]]
            self.assertEqual(wheres, ["messages[0]", "messages[1]"])

    def test_recompute_prefix_reports_false_positives_and_misses_without_touching_original(self):
        # Trial A (Claude Code style false positive on turn 2, real break on turn 3)
        t1 = {"system": "SYS", "messages": [
            {"role": "user", "content": [{"type": "text", "text": "u1", "cache_control": {"type": "ephemeral"}}]},
            {"role": "assistant", "content": "a1"},
        ]}
        t2 = {"system": "SYS", "messages": [
            {"role": "user", "content": "u1"},
            {"role": "assistant", "content": [{"type": "text", "text": "a1", "cache_control": {"type": "ephemeral"}}]},
        ]}
        t3 = json.loads(json.dumps(t2))
        t3["messages"][0]["content"] = "u1 CHANGED"
        # Trial B (Codex Responses: turn 2 changes input[1], legacy only read messages so missed it)
        c1 = {"instructions": "SYS", "input": [{"role": "user", "content": "hello"}]}
        c2 = {"instructions": "SYS", "input": [{"role": "user", "content": "mutated input"}]}

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            tdir_a, tdir_b = root / "cc", root / "codex"
            tdir_a.mkdir()
            tdir_b.mkdir()
            self._write_turn(tdir_a, 1, t1)
            self._write_turn(tdir_a, 2, t2)
            self._write_turn(tdir_a, 3, t3)
            sentinel = {"kv_breaks": [{"turn": 2, "where": "messages[1]"}], "custom_marker": 42}
            (tdir_a / "wiretap_summary.json").write_text(json.dumps(sentinel), encoding="utf-8")

            self._write_turn(tdir_b, 1, c1)
            self._write_turn(tdir_b, 2, c2)
            custom_out = root / "out" / "custom-prefix.json"
            rep_a = recompute_prefix_for_trial(tdir_a, custom_out)
            self.assertTrue(custom_out.is_file())
            self.assertFalse((tdir_a / "prefix-recompute.json").exists())
            self.assertEqual(json.loads((tdir_a / "wiretap_summary.json").read_text()), sentinel)
            self.assertEqual(rep_a["recorded_wiretap_summary_kv_break_count"], 1)
            self.assertEqual(rep_a["false_positive_turns"], [2])
            self.assertEqual(rep_a["false_positive_turn_count"], 1)
            self.assertEqual(rep_a["newly_detected_turns"], [])
            self.assertEqual([b["turn"] for b in rep_a["new_kv_breaks"]], [3])
            self.assertTrue(rep_a["metrics_changed"]["kv_break_count"]["changed"])
            self.assertTrue(rep_a["metrics_changed"]["turns_prefix_status"]["changed"])
            # turn 3 is still a real C3 bust, so boolean c3 stays True for trial A;
            # for a pure false-positive trial C3 flips True -> False.
            self.assertTrue(rep_a["metrics_changed"]["c3_kv_cache_bust"]["before"])
            self.assertTrue(rep_a["metrics_changed"]["c3_kv_cache_bust"]["after"])
            fp_only = root / "fp-only"
            fp_only.mkdir()
            self._write_turn(fp_only, 1, t1)
            self._write_turn(fp_only, 2, t2)
            rep_fp = recompute_prefix_for_trial(fp_only)
            self.assertEqual(rep_fp["false_positive_turns"], [2])
            self.assertTrue(rep_fp["metrics_changed"]["c3_kv_cache_bust"]["changed"])
            self.assertEqual(rep_fp["metrics_changed"]["c3_kv_cache_bust"]["before"], True)
            self.assertEqual(rep_fp["metrics_changed"]["c3_kv_cache_bust"]["after"], False)

            script = Path(__file__).with_name("wiretap_proxy.py")
            out_cli = subprocess.check_output([
                sys.executable, str(script), "recompute-prefix", "--trial-dir", str(tdir_b)
            ])
            rep_b = json.loads(out_cli)
            self.assertEqual(rep_b["newly_detected_turns"], [2])
            self.assertEqual(rep_b["newly_detected_turn_count"], 1)
            self.assertEqual(rep_b["false_positive_turns"], [])
            self.assertTrue((tdir_b / "prefix-recompute.json").is_file())
            self.assertFalse((tdir_b / "wiretap_summary.json").exists())
            self.assertTrue(rep_b["metrics_changed"]["kv_break_count"]["changed"])

    def test_proxy_injects_host_auth_and_never_persists_real_key(self):
        secret = "real-secret-value-not-for-container"
        seen_headers = []

        class Upstream(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_POST(self):
                self.rfile.read(int(self.headers.get("Content-Length") or 0))
                seen_headers.append({k.lower(): v for k, v in self.headers.items()})
                body = json.dumps({"type": "message", "content": [], "usage": {"input_tokens": 1, "output_tokens": 1}}).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

        upstream = ThreadingHTTPServer(("127.0.0.1", 0), Upstream)
        threading.Thread(target=upstream.serve_forever, daemon=True).start()
        try:
            for hdr, expected_header, expected_val in (
                ("Authorization", "authorization", f"Bearer {secret}"),
                ("x-api-key", "x-api-key", secret),
            ):
                seen_headers.clear()
                with tempfile.TemporaryDirectory() as tmp:
                    root = Path(tmp)
                    proxy = ThreadingHTTPServer(
                        ("127.0.0.1", 0),
                        make_handler(
                            f"http://127.0.0.1:{upstream.server_address[1]}",
                            TrialRecorder(root),
                            inject_auth_env="KIANA_TEST_WIRETAP_FAKE_KEY",
                            inject_auth_header=hdr,
                        ),
                    )
                    threading.Thread(target=proxy.serve_forever, daemon=True).start()
                    try:
                        with unittest.mock.patch.dict(os.environ, {"KIANA_TEST_WIRETAP_FAKE_KEY": secret}):
                            req = urllib.request.Request(
                                f"http://127.0.0.1:{proxy.server_address[1]}/trial/t1/v1/messages",
                                data=json.dumps({"model": "m", "messages": [{"role": "user", "content": "hi"}]}).encode(),
                                headers={"Content-Type": "application/json", "Authorization": "Bearer eval-proxy-injected",
                                         "x-api-key": "eval-proxy-injected"},
                                method="POST",
                            )
                            with urllib.request.build_opener(urllib.request.ProxyHandler({})).open(req, timeout=5) as resp:
                                self.assertEqual(resp.status, 200)
                                resp.read()
                            with urllib.request.build_opener(urllib.request.ProxyHandler({})).open(
                                    f"http://127.0.0.1:{proxy.server_address[1]}/_wiretap/flush", timeout=5) as flush:
                                self.assertEqual(flush.status, 200)
                        self.assertEqual(len(seen_headers), 1)
                        self.assertEqual(seen_headers[0].get(expected_header), expected_val)
                        for other in ("authorization", "x-api-key"):
                            if other != expected_header:
                                self.assertNotEqual(seen_headers[0].get(other), "eval-proxy-injected")
                                self.assertNotIn(secret, seen_headers[0].get(other, ""))
                        tdir = root / "t1"
                        for p in sorted(tdir.glob("turn-*")):
                            self.assertNotIn(secret, p.read_text(encoding="utf-8"), f"secret leaked into {p.name}")
                        meta = json.loads((tdir / "turn-0001.meta.json").read_text())
                        meta_hdrs = {k.lower(): v for k, v in meta["request_headers"].items()}
                        self.assertEqual(meta_hdrs.get("authorization"), "<REDACTED>")
                        self.assertEqual(meta_hdrs.get("x-api-key"), "<REDACTED>")
                    finally:
                        proxy.shutdown()
                        proxy.server_close()
        finally:
            upstream.shutdown()
            upstream.server_close()

    def test_cache_control_inside_tool_schema_and_arguments_is_preserved(self):
        base = {
            "system": "SYS",
            "tools": [{
                "name": "configure",
                "input_schema": {
                    "type": "object",
                    "properties": {
                        "cache_control": {"type": "string", "description": "user supplied"},
                    },
                },
            }],
            "messages": [
                {"role": "user", "content": "configure"},
                {"role": "assistant", "content": [
                    {"type": "tool_use", "id": "t1", "name": "configure", "input": {"cache_control": "ephemeral"}},
                ]},
            ],
        }
        schema_changed = json.loads(json.dumps(base))
        schema_changed["tools"][0]["input_schema"]["properties"]["cache_control"]["type"] = "integer"
        args_changed = json.loads(json.dumps(schema_changed))
        args_changed["messages"][1]["content"][0]["input"]["cache_control"] = "persistent"

        self.assertNotEqual(extract_prefix_parts(base)[1], extract_prefix_parts(schema_changed)[1])
        self.assertNotEqual(extract_prefix_parts(schema_changed)[2][1], extract_prefix_parts(args_changed)[2][1])

        # Provider metadata at message-block and tool-entry levels is still ignored
        metadata_only = json.loads(json.dumps(base))
        metadata_only["messages"][0]["content"] = [
            {"type": "text", "text": "configure", "cache_control": {"type": "ephemeral"}}
        ]
        metadata_only["tools"][0]["cache_control"] = {"type": "ephemeral"}
        self.assertEqual(extract_prefix_parts(base), extract_prefix_parts(metadata_only))

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self._write_turn(root, 1, base)
            self._write_turn(root, 2, schema_changed)
            self._write_turn(root, 3, args_changed)
            summary = analyze_trial_dir(root)
            self.assertEqual([b["where"] for b in summary["kv_breaks"]], ["tools", "messages[1]"])

    def test_recompute_prefix_resets_across_turns_missing_request_json(self):
        t1 = {"system": "SYS", "messages": [{"role": "user", "content": "u1"}]}
        t3 = {"system": "SYS", "messages": [{"role": "user", "content": "u1 mutated"}]}
        missing_variants = (
            ("raw_only", lambda root: (root / "turn-0002.req.raw").write_bytes(b'{"system":"SYS"}')),
            ("meta_only", lambda root: (root / "turn-0002.meta.json").write_text(
                json.dumps({"status_code": 200, "response_summary": {}}), encoding="utf-8")),
            ("malformed", lambda root: (
                (root / "turn-0002.req.json").write_text("{not json", encoding="utf-8"),
                (root / "turn-0002.meta.json").write_text(
                    json.dumps({"status_code": 200, "response_summary": {}}), encoding="utf-8"),
            )),
            ("non_object", lambda root: (
                (root / "turn-0002.req.json").write_text("[]", encoding="utf-8"),
                (root / "turn-0002.meta.json").write_text(
                    json.dumps({"status_code": 200, "response_summary": {}}), encoding="utf-8"),
            )),
        )
        for name, write_missing in missing_variants:
            with self.subTest(kind=name), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                self._write_turn(root, 1, t1)
                write_missing(root)
                self._write_turn(root, 3, t3)
                summary = analyze_trial_dir(root)
                self.assertEqual([t["prefix_status"] for t in summary["turns"]], ["initial"] * 3)
                self.assertEqual(summary["kv_breaks"], [])

                report = recompute_prefix_for_trial(root)
                self.assertEqual(report["turns_examined"], len(summary["turns"]))
                self.assertEqual([t["prefix_status"] for t in report["turns"]], ["initial"] * 3)
                self.assertEqual(report["legacy_kv_break_count"], 0)
                self.assertEqual(report["new_kv_break_count"], 0)
                self.assertEqual(report["false_positive_turns"], [])
                self.assertEqual(report["newly_detected_turns"], [])

    def test_responses_input_order_and_appended_developer_keep_prefix(self):
        dev = {"role": "developer", "content": "dev rules"}
        user = {"role": "user", "content": "task"}
        ordered = {"instructions": "sys", "input": [dev, user]}
        swapped = {"instructions": "sys", "input": [user, dev]}
        self.assertEqual(extract_prefix_parts(ordered)[0], extract_prefix_parts(swapped)[0])
        self.assertNotEqual(extract_prefix_parts(ordered)[2], extract_prefix_parts(swapped)[2])

        appended = {"instructions": "sys", "input": [dev, user, {"role": "developer", "content": "extra"}]}
        self.assertEqual(extract_prefix_parts(ordered)[0], extract_prefix_parts(appended)[0])
        self.assertEqual(extract_prefix_parts(ordered)[2], extract_prefix_parts(appended)[2][:2])
        reordered = {"instructions": "sys", "input": [user, dev, {"role": "developer", "content": "extra"}]}

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self._write_turn(root, 1, ordered)
            self._write_turn(root, 2, appended)
            self._write_turn(root, 3, reordered)
            summary = analyze_trial_dir(root)
            self.assertEqual(summary["turns"][1]["prefix_status"], "prefix_preserved")
            self.assertEqual([(b["turn"], b["where"]) for b in summary["kv_breaks"]], [(3, "messages[0]")])

    def test_proxy_rejects_invalid_injected_auth_header_without_leaking_secret(self):
        marker = "sk-host-secret-marker"
        cases = (
            ("x-api-key", f"{marker}\n", True),
            ("x-api-key", f"{marker}\r\nX-Injected: 1", True),
            ("x-api-key", f"{marker}\x00", False),
            ("x-api-key", f"{marker}\u0100", True),
            ("Authorization", f"{marker}\n", True),
            ("Authorization", f"{marker}\r\nX-Injected: 1", True),
        )
        seen = []

        class Upstream(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_POST(self):
                seen.append(self.path)
                self.send_response(200)
                self.end_headers()

        upstream = ThreadingHTTPServer(("127.0.0.1", 0), Upstream)
        threading.Thread(target=upstream.serve_forever, daemon=True).start()
        try:
            for header, secret, via_env in cases:
                with self.subTest(header=header, secret=repr(secret)), tempfile.TemporaryDirectory() as tmp:
                    root = Path(tmp)
                    handler_kwargs = (
                        {"inject_auth_env": "KIANA_TEST_WIRETAP_BAD_KEY"}
                        if via_env else {"inject_auth_value": secret}
                    )
                    proxy = ThreadingHTTPServer(
                        ("127.0.0.1", 0),
                        make_handler(
                            f"http://127.0.0.1:{upstream.server_address[1]}",
                            TrialRecorder(root),
                            inject_auth_header=header,
                            **handler_kwargs,
                        ),
                    )
                    threading.Thread(target=proxy.serve_forever, daemon=True).start()
                    try:
                        def send_bad_request():
                            req = urllib.request.Request(
                                f"http://127.0.0.1:{proxy.server_address[1]}/trial/t1/v1/messages",
                                data=json.dumps({"model": "m", "messages": [{"role": "user", "content": "hi"}]}).encode(),
                                headers={"Content-Type": "application/json"},
                                method="POST",
                            )
                            with self.assertRaises(urllib.error.HTTPError) as ctx:
                                urllib.request.build_opener(urllib.request.ProxyHandler({})).open(req, timeout=5)
                            exc = ctx.exception
                            body = exc.read().decode("utf-8")
                            exc.close()
                            return exc.code, body

                        if via_env:
                            with unittest.mock.patch.dict(os.environ, {"KIANA_TEST_WIRETAP_BAD_KEY": secret}):
                                status, body = send_bad_request()
                        else:
                            status, body = send_bad_request()
                        self.assertEqual(status, 500)
                        payload = json.loads(body)
                        self.assertEqual(payload["error"]["type"], "wiretap_config_error")
                        self.assertNotIn(marker, body)
                        self.assertEqual(seen, [])
                        for path in root.rglob("*"):
                            if path.is_file():
                                self.assertNotIn(
                                    marker,
                                    path.read_text(encoding="utf-8", errors="replace"),
                                    f"secret leaked into {path.name}",
                                )
                    finally:
                        proxy.shutdown()
                        proxy.server_close()
        finally:
            upstream.shutdown()
            upstream.server_close()

    def test_sanitize_transport_error_redacts_header_values(self):
        secret = "sk-host-secret-marker"
        msg = wiretap_proxy._sanitize_transport_error(
            ValueError(f"Invalid header value {repr((secret + chr(10)).encode())}")
        )
        self.assertEqual(msg, "ValueError: Invalid header value <REDACTED>")
        msg_with_secret = wiretap_proxy._sanitize_transport_error(
            ValueError(f"transport rejected header {secret}"), (secret,)
        )
        self.assertNotIn(secret, msg_with_secret)
        self.assertIn("<REDACTED>", msg_with_secret)

    def test_proxy_redacts_transport_error_and_meta_with_injected_header(self):
        secret = "sk-host-secret-marker"
        attempts = []

        class FakeHTTPConnection:
            def __init__(self, *args, **kwargs):
                pass

            def request(self, method, target, body=None, headers=None):
                attempts.append(dict(headers or {}))
                raise ValueError(f"Invalid header value {repr((secret + chr(10)).encode())}")

            def close(self):
                pass

        class FakeClient:
            HTTPConnection = FakeHTTPConnection
            HTTPSConnection = FakeHTTPConnection

            class IncompleteRead(Exception):
                pass

        class FakeHttp:
            client = FakeClient

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            proxy = ThreadingHTTPServer(
                ("127.0.0.1", 0),
                make_handler(
                    "http://127.0.0.1:9",
                    TrialRecorder(root),
                    inject_auth_value=secret,
                    inject_auth_header="x-api-key",
                ),
            )
            threading.Thread(target=proxy.serve_forever, daemon=True).start()
            try:
                with unittest.mock.patch.object(wiretap_proxy, "http", FakeHttp):
                    req = urllib.request.Request(
                        f"http://127.0.0.1:{proxy.server_address[1]}/trial/t1/v1/messages",
                        data=json.dumps({"model": "m", "messages": [{"role": "user", "content": "hi"}]}).encode(),
                        headers={"Content-Type": "application/json"},
                        method="POST",
                    )
                    with self.assertRaises(urllib.error.HTTPError) as ctx:
                        urllib.request.build_opener(urllib.request.ProxyHandler({})).open(req, timeout=5)
                    exc = ctx.exception
                    body = exc.read().decode("utf-8")
                    exc.close()
                    with urllib.request.build_opener(urllib.request.ProxyHandler({})).open(
                            f"http://127.0.0.1:{proxy.server_address[1]}/_wiretap/flush", timeout=5) as flush:
                        self.assertEqual(flush.status, 200)
                self.assertEqual(exc.code, 502)
                self.assertEqual(len(attempts), 1)
                self.assertEqual(attempts[0].get("x-api-key"), secret)
                payload = json.loads(body)
                self.assertEqual(payload["error"]["type"], "wiretap_proxy_error")
                self.assertIn("Invalid header value <REDACTED>", payload["error"]["message"])
                self.assertNotIn(secret, body)

                tdir = root / "t1"
                meta = json.loads((tdir / "turn-0001.meta.json").read_text(encoding="utf-8"))
                self.assertEqual(meta["status_code"], 0)
                self.assertIn("Invalid header value <REDACTED>", meta["error"])
                self.assertNotIn(secret, meta["error"])
                for path in tdir.glob("turn-*"):
                    self.assertNotIn(
                        secret,
                        path.read_text(encoding="utf-8", errors="replace"),
                        f"secret leaked into {path.name}",
                    )
            finally:
                proxy.shutdown()
                proxy.server_close()


if __name__ == "__main__":
    unittest.main()

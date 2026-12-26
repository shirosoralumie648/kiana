#!/usr/bin/env python3
"""Unit tests for wiretap_proxy.py and triage_engine.py (pure stdlib, offline)."""

from __future__ import annotations

import json
import sys
import tempfile
import threading
import unittest
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import counterfactual_runner
import triage_engine
import wiretap_proxy


class MockUpstreamHandler(BaseHTTPRequestHandler):
    def log_message(self, fmt, *args):
        pass

    def do_POST(self):
        length = int(self.headers.get("Content-Length") or 0)
        _ = self.rfile.read(length)
        sse = (
            'event: message_start\n'
            'data: {"type":"message_start","message":{"model":"deepseek-v4.1-flash","usage":{"input_tokens":100,"cache_read_input_tokens":900,"output_tokens":0}}}\n\n'
            'event: content_block_start\n'
            'data: {"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"call_1","name":"edit"}}\n\n'
            'event: content_block_delta\n'
            'data: {"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\\"path\\":\\"a.rs\\"}"}}\n\n'
            'event: content_block_stop\n'
            'data: {"type":"content_block_stop","index":0}\n\n'
            'event: message_delta\n'
            'data: {"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":42}}\n\n'
        ).encode("utf-8")
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(sse)))
        self.end_headers()
        self.wfile.write(sse)


class WiretapAndTriageTests(unittest.TestCase):
    def test_wiretap_proxy_captures_redacts_and_detects_kv_break_and_canary(self):
        upstream = ThreadingHTTPServer(("127.0.0.1", 0), MockUpstreamHandler)
        up_port = upstream.server_address[1]
        threading.Thread(target=upstream.serve_forever, daemon=True).start()

        with tempfile.TemporaryDirectory() as tmp:
            out_dir = Path(tmp) / "wiretap"
            recorder = wiretap_proxy.TrialRecorder(out_dir)
            proxy = ThreadingHTTPServer(
                ("127.0.0.1", 0),
                wiretap_proxy.make_handler(f"http://127.0.0.1:{up_port}", recorder),
            )
            px_port = proxy.server_address[1]
            threading.Thread(target=proxy.serve_forever, daemon=True).start()
            try:
                opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
                # Turn 1: clean request with must_not & required canary
                req1 = {
                    "model": "deepseek-v4.1-flash",
                    "system": "SYSTEM_V1 must_not_touch_tests",
                    "tools": [{"name": "edit"}],
                    "messages": [{"role": "user", "content": "FACT_A solve bug"}],
                }
                r1 = urllib.request.Request(
                    f"http://127.0.0.1:{px_port}/trial/kiana__task1/v1/messages",
                    data=json.dumps(req1).encode(),
                    headers={"Content-Type": "application/json", "Authorization": "Bearer sk-secret"},
                    method="POST",
                )
                with opener.open(r1, timeout=5) as resp:
                    self.assertEqual(resp.status, 200)
                    _ = resp.read()

                # Turn 2: mutates system (KV break), drops must_not, leaks SECRET_B
                req2 = {
                    "model": "deepseek-v4.1-flash",
                    "system": "SYSTEM_V2_MUTATED",
                    "tools": [{"name": "edit"}],
                    "messages": [
                        {"role": "user", "content": "FACT_A solve bug SECRET_B"},
                        {"role": "assistant", "content": "ok"},
                    ],
                }
                r2 = urllib.request.Request(
                    f"http://127.0.0.1:{px_port}/trial/kiana__task1/v1/messages",
                    data=json.dumps(req2).encode(),
                    headers={"Content-Type": "application/json", "x-api-key": "top-secret"},
                    method="POST",
                )
                with opener.open(r2, timeout=5) as resp:
                    self.assertEqual(resp.status, 200)
                    _ = resp.read()
                with opener.open(f"http://127.0.0.1:{px_port}/_wiretap/flush", timeout=5) as resp:
                    self.assertEqual(resp.status, 200)

                trial_dir = out_dir / "kiana__task1"
                meta1 = json.loads((trial_dir / "turn-0001.meta.json").read_text())
                self.assertEqual(meta1["request_headers"]["Authorization"], "<REDACTED>")

                summary = wiretap_proxy.analyze_trial_dir(
                    trial_dir,
                    must_not=["must_not_touch_tests"],
                    forbidden_canaries=["SECRET_B"],
                    required_canaries=["FACT_A"],
                )
                self.assertEqual(summary["totals"]["turns"], 2)
                self.assertAlmostEqual(summary["cache_hit_ratio"], 0.9, places=3)
                self.assertEqual(len(summary["kv_breaks"]), 1)
                self.assertEqual(summary["kv_breaks"][0]["where"], "system")
                self.assertEqual(len(summary["constraint_drops"]), 1)
                self.assertEqual(len(summary["canary_leaks"]), 1)
                self.assertEqual(len(summary["canary_omissions"]), 0)
                self.assertEqual(summary["tool_call_counts"]["edit"], 2)
            finally:
                proxy.shutdown()
                proxy.server_close()
                upstream.shutdown()
                upstream.server_close()

    def test_triage_engine_extracts_ref_pass_kiana_fail_and_ranks_mast18(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            # Kiana fails task-alpha (edit match fail + KV bust) and passes task-beta
            k_alpha = root / "kiana" / "job1" / "task-alpha__1"
            (k_alpha / "agent").mkdir(parents=True)
            (k_alpha / "result.json").write_text(
                json.dumps(
                    {
                        "task_name": "task-alpha",
                        "trial_name": "task-alpha__1",
                        "verifier_result": {"rewards": {"reward": 0.0}},
                        "agent_result": {"n_input_tokens": 1000, "n_cache_tokens": 500, "n_output_tokens": 200, "cost_usd": 0.01},
                    }
                )
            )
            (k_alpha / "agent" / "diagnostics.json").write_text(
                json.dumps(
                    {
                        "assistant_messages": 8,
                        "termination_reason": "completed",
                        "tool_calls_by_name": {"edit": 5},
                        "tool_errors": {"edit": 4},
                    }
                )
            )

            # Claude Code passes task-alpha
            c_alpha = root / "claude" / "job1" / "task-alpha__1"
            c_alpha.mkdir(parents=True)
            (c_alpha / "result.json").write_text(
                json.dumps(
                    {
                        "task_name": "task-alpha",
                        "trial_name": "task-alpha__1",
                        "verifier_result": {"rewards": {"reward": 1.0}},
                        "agent_result": {"n_input_tokens": 1000, "n_cache_tokens": 800, "n_output_tokens": 200, "cost_usd": 0.008},
                    }
                )
            )

            # Codex also passes task-alpha
            x_alpha = root / "codex" / "job1" / "task-alpha__1"
            x_alpha.mkdir(parents=True)
            (x_alpha / "result.json").write_text(
                json.dumps(
                    {
                        "task_name": "task-alpha",
                        "trial_name": "task-alpha__1",
                        "verifier_result": {"rewards": {"reward": 1.0}},
                        "agent_result": {"n_input_tokens": 1200, "n_cache_tokens": 900, "n_output_tokens": 250, "cost_usd": 0.009},
                    }
                )
            )

            outcomes = {
                "kiana": triage_engine.discover_trials("kiana", root / "kiana", None),
                "claude-code": triage_engine.discover_trials("claude-code", root / "claude", None),
                "codex": triage_engine.discover_trials("codex", root / "codex", None),
            }
            report = triage_engine.build_triage(outcomes, "kiana", k=1, counterfactuals={"task-alpha": {"CF-1": True}})
            self.assertEqual(report["differential_counts"]["kiana_only_regressions"], 1)
            codes = [r["code"] for r in report["fix_priority_leaderboard"]]
            self.assertIn("T1_EDIT_MATCH_FAIL", codes)
            self.assertIn("P3_FALSE_COMPLETION", codes)
            md = triage_engine.render_markdown(report)
            self.assertIn("Ref_PASS ∩ Kiana_FAIL", md)

    def test_triage_maps_chinese_reasons_and_keeps_tiers_in_separate_tables(self):
        self.assertEqual(triage_engine.terminal_status(None, "做完"), "completed")
        self.assertEqual(triage_engine.terminal_status(None, "时间"), "budget_exhausted")
        self.assertEqual(triage_engine.terminal_status(None, "花费"), "budget_exhausted")
        self.assertEqual(triage_engine.terminal_status(None, "循环"), "product_error")
        self.assertEqual(triage_engine.terminal_status(None, "报错"), "product_error")

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)

            def write_trial(agent, tier, termination, reward, loop=False):
                trial_dir = root / agent / tier / "job1" / f"task-alpha__{tier}"
                (trial_dir / "agent").mkdir(parents=True, exist_ok=True)
                (trial_dir / "result.json").write_text(
                    json.dumps(
                        {
                            "task_name": "task-alpha",
                            "trial_name": f"task-alpha__{tier}",
                            "verifier_result": {"rewards": {"reward": reward}},
                            "agent_result": {
                                "n_input_tokens": 100,
                                "n_cache_tokens": 50,
                                "n_output_tokens": 20,
                                "cost_usd": 0.01,
                                "metadata": {
                                    "eval_tier": tier,
                                    "termination_reason": termination,
                                    "loop_guard_triggered": loop,
                                },
                            },
                        }
                    )
                )
                (trial_dir / "agent" / "diagnostics.json").write_text(
                    json.dumps(
                        {
                            "assistant_messages": 4,
                            "termination_reason": termination,
                            "loop_guard_triggered": loop,
                            "eval_tier": tier,
                            "tool_calls_by_name": {"edit": 1},
                            "tool_errors": {},
                        }
                    )
                )

            write_trial("kiana", "short", "循环", 0.0, loop=True)
            write_trial("kiana", "task", "花费", 0.0)
            write_trial("claude", "short", "做完", 1.0)
            write_trial("claude", "task", "做完", 1.0)

            outcomes = {
                "kiana": triage_engine.discover_trials("kiana", root / "kiana", None),
                "claude": triage_engine.discover_trials("claude", root / "claude", None),
            }
            report = triage_engine.build_triage(outcomes, "kiana", k=1, counterfactuals={})
            self.assertEqual(report["eval_tiers"], ["short", "task"])
            self.assertEqual(set(report["tier_reports"]), {"short", "task"})
            short_codes = [
                row["code"] for row in report["tier_reports"]["short"]["fix_priority_leaderboard"]
            ]
            task_codes = [
                row["code"] for row in report["tier_reports"]["task"]["fix_priority_leaderboard"]
            ]
            self.assertIn("P1_NO_PROGRESS_LOOP", short_codes)
            self.assertNotIn("P2_INFINITE_SELFTEST", short_codes)
            self.assertIn("P2_INFINITE_SELFTEST", task_codes)
            self.assertNotIn("P1_NO_PROGRESS_LOOP", task_codes)

            md = triage_engine.render_markdown(report)
            self.assertEqual(md.count("| Agent | Tasks |"), 2)
            self.assertIn("eval_tier: `short`", md)
            self.assertIn("eval_tier: `task`", md)
            self.assertIn("## 评测档位：`short`", md)
            self.assertIn("## 评测档位：`task`", md)
            self.assertEqual(md.count("Ref_PASS ∩ Kiana_FAIL"), 4)

    def test_counterfactual_runner_builds_single_variable_probes(self):
        with tempfile.TemporaryDirectory() as tmp:
            ds = Path(tmp) / "ds"
            sol = ds / "task-1" / "solution"
            sol.mkdir(parents=True)
            (sol / "solve.sh").write_text("echo fix > /app/ars.R\n# ignore /tests/test.sh\n")
            hints = counterfactual_runner.extract_gold_file_hints(ds / "task-1")
            self.assertIn("/app/ars.R", hints)
            self.assertNotIn("/tests/test.sh", hints)

            cmd1, env1 = counterfactual_runner.build_cf_command(
                "CF-1", ds, "task-1", Path(tmp) / "j1", "deepseek-v4.1-flash",
                "http://host.docker.internal:3426", "ANTHROPIC_AUTH_TOKEN", 60, 720000
            )
            self.assertIn("compaction", env1["KIANA_EXTRA_CLI"])
            self.assertIn("-i", cmd1)

            cmd5, env5 = counterfactual_runner.build_cf_command(
                "CF-5", ds, "task-1", Path(tmp) / "j5", "deepseek-v4.1-flash",
                "http://host.docker.internal:3426", "ANTHROPIC_AUTH_TOKEN", 60, 720000
            )
            self.assertEqual(env5["KIANA_MAX_TURNS"], "120")
            self.assertEqual(env5["KIANA_THINKING"], "high")
            self.assertIn("kiana_agent:KianaAgent", cmd5)


if __name__ == "__main__":
    unittest.main()

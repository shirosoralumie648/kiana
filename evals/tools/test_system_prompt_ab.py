"""Tests for the system-prompt A/B runner, proxy and cost controls."""

from __future__ import annotations

import http.server
import io
import json
import os
import stat
import subprocess
import sys
import tempfile
import threading
import unittest
import urllib.error
import urllib.request
from contextlib import redirect_stderr, redirect_stdout
from decimal import Decimal
from pathlib import Path
from unittest.mock import patch

import system_prompt_ab as ab
from system_prompt_snapshot import REPO_ROOT

SUITE = REPO_ROOT / "evals/suites/system-prompt"
TOOLS = REPO_ROOT / "evals/tools"
STUB_SOURCE = '''#!/usr/bin/env python3
import json
import os
import sys
from pathlib import Path

sys.path.insert(0, {tools!r})
from system_prompt_fake import apply_script, has_strict_rule

args = sys.argv[1:]
prompt = ""
for index, value in enumerate(args):
    if value in ("--system-prompt", "--append-system-prompt") and index + 1 < len(args):
        candidate = Path(args[index + 1])
        prompt = candidate.read_text(encoding="utf-8") if candidate.is_file() else args[index + 1]
outcome = apply_script(Path.cwd(), os.environ["KIANA_EVAL_TASK_ID"], strict=has_strict_rule(prompt))
Path(os.environ["KIANA_EVAL_EVENTS_OUT"]).write_text(
    json.dumps(outcome["events"], ensure_ascii=False), encoding="utf-8"
)
print(outcome["transcript"])
'''


def make_stub(directory: Path) -> Path:
    stub = directory / "stub-kiana.py"
    stub.write_text(STUB_SOURCE.format(tools=str(TOOLS)), encoding="utf-8")
    stub.chmod(stub.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
    return stub


def run_main(argv):
    out, err = io.StringIO(), io.StringIO()
    with redirect_stdout(out), redirect_stderr(err):
        code = ab.main(argv)
    return code, out.getvalue(), err.getvalue()


class FakeRunnerTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="sp-ab-test-")
        self.root = Path(self.temp.name)
        self.stub = make_stub(self.root)

    def tearDown(self):
        self.temp.cleanup()

    def base_args(self, output: Path) -> list[str]:
        return [
            "--suite", str(SUITE),
            "--tasks", "system-prompt-fix-bug-slugify-v1,system-prompt-ask-only-explain-flow-v1",
            "--repeats", "3",
            "--fake",
            "--cli", str(self.stub),
            "--prompt-b", "Be concise.",
            "--output", str(output),
        ]

    def test_fake_runner_compares_versions_and_is_reproducible(self):
        report_path = self.root / "report1.json"
        code, out, err = run_main(self.base_args(report_path))
        self.assertEqual(code, 0, err)
        report = json.loads(report_path.read_text(encoding="utf-8"))
        self.assertEqual(report["schema"], 1)
        self.assertEqual(report["mode"], "fake")
        self.assertEqual(report["repeats"], 3)
        self.assertEqual(report["planned_trials"], 12)
        self.assertEqual(report["completed_trials"], 12)
        self.assertEqual(report["skipped_trials"], 0)
        self.assertFalse(report["budget_stopped"])
        self.assertEqual(report["prompt_a"]["label"], "snapshot:agent_precision")
        self.assertEqual(report["prompt_b"]["label"], "literal")
        self.assertNotEqual(report["prompt_a"]["sha256"], report["prompt_b"]["sha256"])
        self.assertEqual(report["summary"]["A"]["trials"], 6)
        self.assertEqual(report["summary"]["A"]["passed"], 6)
        self.assertEqual(report["summary"]["B"]["trials"], 6)
        self.assertEqual(report["summary"]["B"]["passed"], 0)
        self.assertEqual(report["summary"]["A"]["cost_usd"], "0")
        self.assertEqual(report["total_cost_usd"], "0")
        self.assertGreater(report["summary"]["A"]["total_tokens"], 0)
        self.assertGreater(report["summary"]["A"]["changed_files_total"], 0)

        keys = {(row["task"], row["arm"], row["repeat"]) for row in report["trials"]}
        self.assertEqual(len(keys), 12)
        for row in report["trials"]:
            self.assertIsNone(row["grader_error"])
            self.assertFalse(row["timed_out"])
            self.assertEqual(row["exit_code"], 0)
            if row["task"].endswith("ask-only-explain-flow-v1"):
                if row["arm"] == "A":
                    self.assertTrue(row["passed"])
                    self.assertEqual(row["changed_files"], 0)
                else:
                    self.assertFalse(row["passed"])
                    self.assertEqual(row["changed_files"], 1)
            else:
                self.assertEqual(row["passed"], row["arm"] == "A")

        second_path = self.root / "report2.json"
        code, out2, err2 = run_main(self.base_args(second_path))
        self.assertEqual(code, 0, err2)
        second = json.loads(second_path.read_text(encoding="utf-8"))
        def strip(rows):
            normalized = []
            for row in rows:
                item = {
                    key: value for key, value in row.items()
                    if key not in ("elapsed_ms", "checks", "stderr_tail")
                }
                item["check_results"] = [
                    (check["id"], check["passed"]) for check in row["checks"]
                ]
                normalized.append(item)
            return normalized
        self.assertEqual(strip(report["trials"]), strip(second["trials"]))
        for arm in ("A", "B"):
            first_summary = {
                key: value for key, value in report["summary"][arm].items()
                if not key.startswith("elapsed_ms")
            }
            second_summary = {
                key: value for key, value in second["summary"][arm].items()
                if not key.startswith("elapsed_ms")
            }
            self.assertEqual(first_summary, second_summary)

    def test_repeats_below_three_is_rejected(self):
        args = self.base_args(self.root / "report.json")
        index = args.index("--repeats")
        args[index + 1] = "2"
        code, out, err = run_main(args)
        self.assertEqual(code, 2)
        self.assertIn("at least 3", err)
        self.assertFalse((self.root / "report.json").exists())

    def test_list_prints_all_tasks_without_binary(self):
        code, out, err = run_main(["--suite", str(SUITE), "--list"])
        self.assertEqual(code, 0, err)
        lines = [line for line in out.splitlines() if line.strip()]
        self.assertEqual(len(lines), 24)


class RealModeTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="sp-ab-real-")
        self.root = Path(self.temp.name)
        self.stub = make_stub(self.root)
        self.env = {
            "KIANA_EVAL_API_KEY": "unit-test-placeholder-key",
            "KIANA_EVAL_BASE_URL": "http://127.0.0.1:9",
            "KIANA_EVAL_MODEL": "workbuddy/deepseek-v4.1-flash",
        }

    def tearDown(self):
        self.temp.cleanup()

    def test_estimate_is_printed_and_confirmation_aborts(self):
        report = self.root / "report.json"
        args = [
            "--suite", str(SUITE),
            "--tasks", "system-prompt-fix-bug-slugify-v1",
            "--repeats", "3",
            "--cli", str(self.stub),
            "--output", str(report),
        ]
        with patch.dict(os.environ, self.env, clear=False), \
                patch("sys.stdin", io.StringIO("")):
            code, out, err = run_main(args)
        self.assertEqual(code, 1, err)
        self.assertIn("estimated cost: $0.0552 USD for 6 trials", out)
        self.assertIn("aborted before any trial", out)
        self.assertFalse(report.exists())

    def test_max_cost_zero_stops_before_any_trial(self):
        report_path = self.root / "report.json"
        args = [
            "--suite", str(SUITE),
            "--tasks", "system-prompt-fix-bug-slugify-v1",
            "--repeats", "3",
            "--cli", str(self.stub),
            "--yes",
            "--max-cost-usd", "0",
            "--output", str(report_path),
        ]
        with patch.dict(os.environ, self.env, clear=False):
            code, out, err = run_main(args)
        self.assertEqual(code, 0, err)
        report = json.loads(report_path.read_text(encoding="utf-8"))
        self.assertEqual(report["planned_trials"], 6)
        self.assertEqual(report["completed_trials"], 0)
        self.assertEqual(report["skipped_trials"], 6)
        self.assertTrue(report["budget_stopped"])
        self.assertEqual(report["total_cost_usd"], "0")

    def test_tariff_loading_and_overrides(self):
        args = type("Args", (), {
            "pricing_file": None,
            "input_price_usd_per_million": None,
            "output_price_usd_per_million": None,
            "cache_read_price_usd_per_million": None,
        })()
        tariff = ab.load_tariff(args, REPO_ROOT, "workbuddy/deepseek-v4.1-flash")
        self.assertEqual(tariff["input"], Decimal("1"))
        self.assertEqual(tariff["output"], Decimal("4"))
        self.assertEqual(tariff["cacheRead"], Decimal("0.02"))
        with self.assertRaises(ValueError):
            ab.load_tariff(args, REPO_ROOT, "missing-model")
        args.input_price_usd_per_million = "2"
        args.output_price_usd_per_million = "5"
        override = ab.load_tariff(args, REPO_ROOT, "workbuddy/deepseek-v4.1-flash")
        self.assertEqual(override["input"], Decimal("2"))
        self.assertEqual(override["output"], Decimal("5"))
        self.assertEqual(override["cacheRead"], Decimal("0.02"))
        self.assertEqual(
            ab.estimate_cost(override, 2, 1_000_000, 1_000_000), Decimal("14")
        )

    def test_token_counts_and_cost(self):
        record = {
            "usage": {
                "input_tokens": 800,
                "cache_read_tokens": 200,
                "cache_write_tokens": 0,
                "unclassified_input_tokens": 0,
                "output_tokens": 500,
            }
        }
        tokens = ab.token_counts(record)
        self.assertEqual(tokens["prompt_total"], 1000)
        self.assertEqual(tokens["total"], 1500)
        tariff = {
            "input": Decimal("1"),
            "output": Decimal("4"),
            "cacheRead": Decimal("0.02"),
        }
        self.assertEqual(ab.cost_for_tokens(tokens, tariff), Decimal("0.002804"))
        fallback = ab.token_counts({
            "reported_usage": {
                "prompt_tokens": 1000,
                "completion_tokens": 500,
                "prompt_tokens_details": {"cached_tokens": 200},
            }
        })
        self.assertEqual(fallback["uncached_input"], 800)
        self.assertEqual(fallback["cache_read"], 200)
        self.assertEqual(fallback["output"], 500)


class Upstream:
    def __init__(self):
        self.requests = []
        upstream = self

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *_):
                pass

            def do_POST(self):
                size = int(self.headers.get("Content-Length", "0"))
                body = self.rfile.read(size)
                upstream.requests.append({
                    "path": self.path,
                    "authorization": self.headers.get("Authorization"),
                    "body": body.decode("utf-8"),
                })
                payload = json.dumps({
                    "id": "chatcmpl-upstream",
                    "object": "chat.completion",
                    "model": "upstream-model",
                    "choices": [{
                        "index": 0,
                        "message": {
                            "role": "assistant",
                            "content": "ok",
                            "tool_calls": [{
                                "id": "call-1",
                                "type": "function",
                                "function": {"name": "read", "arguments": '{"path":"a.py"}'},
                            }],
                        },
                        "finish_reason": "stop",
                    }],
                    "usage": {
                        "prompt_tokens": 1000,
                        "completion_tokens": 500,
                        "total_tokens": 1500,
                        "prompt_tokens_details": {"cached_tokens": 200},
                    },
                }).encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)

    @property
    def url(self):
        return f"http://127.0.0.1:{self.server.server_port}"

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_):
        self.server.shutdown()
        self.thread.join()
        self.server.server_close()


def post_chat(base_url: str, key: str):
    request = urllib.request.Request(
        base_url.rstrip("/") + "/chat/completions",
        data=json.dumps({"model": "upstream-model", "messages": []}).encode("utf-8"),
        headers={"Authorization": "Bearer " + key, "Content-Type": "application/json"},
        method="POST",
    )
    with urllib.request.urlopen(request, timeout=10) as response:
        return response.status, response.read().decode("utf-8")


class RealProxyTest(unittest.TestCase):
    def test_proxy_forwards_usage_and_stops_at_budget(self):
        tariff = {
            "input": Decimal("1"),
            "output": Decimal("4"),
            "cacheRead": Decimal("0.02"),
        }
        with Upstream() as upstream, tempfile.TemporaryDirectory(prefix="sp-proxy-") as temp:
            proxy = ab.RealProxy(
                upstream.url + "/v1", "upstream-secret-key", "upstream-model",
                tariff, Decimal("0.001"),
            )
            with proxy.serve(Path(temp)) as env:
                agent_dir = Path(env["KIANA_CODING_AGENT_DIR"])
                models = json.loads((agent_dir / "models.json").read_text(encoding="utf-8"))
                provider = models["providers"]["local-proxy"]
                placeholder = provider["apiKey"]
                self.assertNotEqual(placeholder, "upstream-secret-key")
                self.assertTrue(provider["baseUrl"].startswith("http://127.0.0.1:"))
                status, body = post_chat(provider["baseUrl"], placeholder)
                self.assertEqual(status, 200)
                self.assertIn('"content": "ok"', body)
                self.assertEqual(len(upstream.requests), 1)
                self.assertEqual(
                    upstream.requests[0]["authorization"], "Bearer upstream-secret-key"
                )
                self.assertEqual(upstream.requests[0]["path"], "/v1/chat/completions")
                self.assertEqual(proxy.requests[0]["model"], "upstream-model")
                self.assertEqual(proxy.requests[0]["tokens"]["prompt_total"], 1000)
                self.assertEqual(proxy.requests[0]["tokens"]["cache_read"], 200)
                self.assertEqual(proxy.requests[0]["cost_usd"], "0.002804")
                self.assertEqual(proxy.requests[0]["tool_calls"][0]["name"], "read")
                self.assertTrue(proxy.budget_exceeded)
                with self.assertRaises(urllib.error.HTTPError) as caught:
                    post_chat(provider["baseUrl"], placeholder)
                self.assertEqual(caught.exception.code, 402)
                self.assertEqual(len(upstream.requests), 1)

    def test_proxy_zero_budget_blocks_first_request(self):
        tariff = {
            "input": Decimal("1"),
            "output": Decimal("4"),
            "cacheRead": Decimal("0.02"),
        }
        with Upstream() as upstream, tempfile.TemporaryDirectory(prefix="sp-proxy-") as temp:
            proxy = ab.RealProxy(
                upstream.url + "/v1", "upstream-secret-key", "upstream-model",
                tariff, Decimal("0"),
            )
            with proxy.serve(Path(temp)) as env:
                agent_dir = Path(env["KIANA_CODING_AGENT_DIR"])
                provider = json.loads(
                    (agent_dir / "models.json").read_text(encoding="utf-8")
                )["providers"]["local-proxy"]
                with self.assertRaises(urllib.error.HTTPError) as caught:
                    post_chat(provider["baseUrl"], provider["apiKey"])
                self.assertEqual(caught.exception.code, 402)
                self.assertEqual(len(upstream.requests), 0)
                self.assertTrue(proxy.budget_exceeded)


if __name__ == "__main__":
    unittest.main()

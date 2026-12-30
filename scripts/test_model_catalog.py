#!/usr/bin/env python3
"""Account-specific catalogs, manual overrides and local observations on loopback."""
import json
import os
import pty
from pathlib import Path
import subprocess
import tempfile
import threading
import unittest

import test_agent_tui as agent
import test_terminal_mouse as mouse
import test_work_team_tui as work


class Gateway(agent.Model):
    def chunk(self, delta, finish=None):
        n = len(self.server.requests)
        if finish:
            delta = {"content": f"\nCATALOG-REPLY-{n}"}
        usage = dict(prompt_tokens=11, completion_tokens=2, total_tokens=13,
                     completion_tokens_details={"reasoning_tokens": 1 if n == 2 else 0})
        chunk = dict(id="catalog-terminal", model=self.server.requests[-1]["model"], created=0,
                     object="chat.completion.chunk", usage=usage,
                     choices=[dict(index=0, delta={"role": "assistant", **delta}, finish_reason=finish)])
        self.wfile.write(("data: " + json.dumps(chunk) + "\n\n").encode())
        self.wfile.flush()

    def do_POST(self):
        self.server.posts.append(self.path)
        if self.path != "/v1/responses":
            return super().do_POST()
        request = json.loads(self.rfile.read(int(self.headers["content-length"])))
        self.server.requests.append(request)
        item = dict(type="message", id="msg_catalog", role="assistant")
        part = dict(type="output_text", text="RESPONSES-OK", annotations=[])
        done = dict(item, status="completed", content=[part])
        events = [
            dict(type="response.output_item.added", item=dict(item, status="in_progress", content=[])),
            dict(type="response.content_part.added", part=dict(part, text="")),
            dict(type="response.output_text.delta", delta=part["text"]),
            dict(type="response.output_item.done", item=done),
            dict(type="response.completed", response=dict(
                id="resp_catalog", status="completed", output=[done],
                usage=dict(input_tokens=10, output_tokens=2, total_tokens=12))),
        ]
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for i, event in enumerate(events):
            event.update(output_index=0, sequence_number=i)
            self.wfile.write(("data: " + json.dumps(event) + "\n\n").encode())

    def do_GET(self):
        self.server.gets.append((self.path, self.headers.get("Authorization")))
        if self.path != "/v1/models":
            return self.send_error(404)
        if self.server.delay:
            self.server.entered.set()
            self.server.release.wait(timeout=8)
        data = json.dumps({"data": self.server.models}).encode()
        self.send_response(self.server.status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def configure(case):
    # #289 enables memory by default for trusted sessions and writes the user
    # scope to `~/.kiana/memory`. With HOME and cwd both at root, the next
    # launch mistakes that directory for the project's `.kiana/memory` trust
    # resource. Keep HOME in a sibling temp dir so user memory and project
    # metadata stay out of the workspace.
    home = tempfile.TemporaryDirectory(dir=case.root.parent)
    case.addCleanup(home.cleanup)
    case.env["HOME"] = case.env["USERPROFILE"] = home.name
    server = case.server
    server.RequestHandlerClass = Gateway
    server.delay = False
    server.release = threading.Event()
    case.addCleanup(server.release.set)
    server.entered = threading.Event()
    server.status = 200
    server.gets = []
    server.posts = []
    server.models = [
        dict(id="fresh-a", context_length=65536, max_output_tokens=7000,
             supported_reasoning_efforts=["off", "low", "high"], capabilities=dict(vision=True)),
        dict(id="fresh-b", context_length=32768, max_output_tokens=6000),
    ]
    case.env.pop("KIANA_OFFLINE")
    case.env["KIANA_SKIP_VERSION_CHECK"] = "1"
    case.cli.remove("--offline")
    case.config = case.root / "agent" / "models.json"
    case.provider = dict(api="openai-completions", baseUrl=f"http://127.0.0.1:{server.server_port}/v1",
                         apiKey="test-key", models={
                             "fresh-a": {"mode": "override", "contextWindow": 49152,
                                         "thinking": {"supportedLevels": ["off", "high"]}},
                             "fresh-b": {"mode": "override", "capabilities": {"tools": False}}})
    case.config.write_text(json.dumps({"providers": {"fixture": case.provider}}))
    (case.root / "agent" / "settings.json").write_text(
        json.dumps(dict(defaultProvider="fixture", defaultModel="fresh-a")))


class CatalogCli(unittest.TestCase):
    setUp = work.Desk.setUp
    start = configure

    def invoke(self, *args, ok=True, stdin=None):
        result = subprocess.run([self.cli[0], *args], env=self.env, cwd=self.root, text=True,
                                capture_output=True, input=stdin, timeout=25)
        self.assertNotIn("test-key", result.stdout + result.stderr)
        if ok:
            self.assertEqual(result.returncode, 0, result.stderr)
        return result

    def test_native_and_keyless_channels_are_discovered_with_separate_auth(self):
        class Native(Gateway):
            def do_GET(self):
                self.server.gets.append((self.path, self.headers.get("Authorization"),
                                         self.headers.get("x-api-key"), self.headers.get("x-goog-api-key")))
                if self.path == "/gemini/v1beta/models":
                    body = dict(models=[dict(name="models/native-g", inputTokenLimit=24000,
                                             outputTokenLimit=3000, supportedGenerationMethods=["generateContent"])])
                elif self.path == "/messages/v1/models":
                    body = dict(data=[dict(id="native-a", max_input_tokens=42000, max_tokens=7000)])
                elif self.path == "/local/v1/models":
                    body = dict(data=[dict(id="native-l", context_length=64000)])
                else:
                    return self.send_error(404)
                data = json.dumps(body).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

        self.server.RequestHandlerClass = Native
        base = f"http://127.0.0.1:{self.server.server_port}"
        providers = {
            "local": dict(api="openai-completions", baseUrl=base + "/local", auth={"kind": "none"}),
            "messages": dict(api="anthropic-messages", baseUrl=base + "/messages", apiKey="test-key-a"),
            "gemini": dict(api="google-generative-ai", baseUrl=base + "/gemini", apiKey="test-key-g"),
        }
        self.config.write_text(json.dumps({"providers": providers}))
        expected = {("messages", "native-a", "42K"), ("gemini", "native-g", "24K"),
                    ("local", "native-l", "64K")}
        for args in ([], ["--offline"]):
            listing = self.invoke(*args, "--list-models").stdout
            self.assertEqual({tuple(row.split()[:3]) for row in listing.splitlines() if "native-" in row},
                             expected)
        self.assertCountEqual(self.server.gets, [
            ("/gemini/v1beta/models", None, None, "test-key-g"),
            ("/messages/v1/models", None, "test-key-a", None),
            ("/local/v1/models", None, None, None),
        ])
        self.assertFalse(self.server.requests)

    def test_automatic_discovery_does_not_invoke_credential_helpers(self):
        marker = self.root / "unexpected-call"
        helper = self.root / "credential-helper"
        helper.write_text(f"#!/bin/sh\necho called > '{marker}'\necho test-key\n")
        helper.chmod(0o700)
        providers = {
            "helper-key": dict(self.provider, apiKey=f"!{helper}"),
            "helper-header": dict(self.provider, headers={"X-Test": f"!{helper}"}),
        }
        self.config.write_text(json.dumps({"providers": providers}))
        self.invoke("--list-models")
        self.assertFalse(marker.exists())
        self.assertFalse(self.server.gets)
        self.assertFalse(self.requests)

    def test_refresh_empty_cache_and_discovery_switch(self):
        self.invoke("--help")
        self.invoke("--offline", "--list-models")
        self.assertFalse(self.server.gets)
        listing = self.invoke("--list-models").stdout
        self.assertIn("fresh-a", listing)
        self.assertIn("fresh-b", listing)
        self.assertEqual(self.server.gets, [("/v1/models", "Bearer test-key")])
        self.server.status = 503
        cached = self.invoke("--list-models")
        self.assertIn("fresh-b", cached.stdout)
        self.assertIn("cached", cached.stderr)
        self.server.status = 200
        self.server.models.clear()
        self.assertNotIn("fresh-b", self.invoke("--list-models").stdout)
        self.assertNotIn("fresh-a", self.invoke("--offline", "--list-models").stdout)
        self.provider["discoverModels"] = False
        self.config.write_text(json.dumps({"providers": {"fixture": self.provider}}))
        self.invoke("--list-models")
        self.assertEqual(len(self.server.gets), 3)
        self.assertFalse(self.server.requests)

    def test_wiki_overlay_resolves_environment_key_and_overrides_one_protocol(self):
        wiki = Path(__file__).resolve().parents[1] / "docs/wiki/user/models-and-providers.md"
        example = wiki.read_text().split("models.d/gateway.json`", 1)[1]
        config = json.loads(example.split("```json\n", 1)[1].split("```", 1)[0])
        config["providers"]["my-gateway"]["baseUrl"] = self.provider["baseUrl"]
        overlays = self.config.parent / "models.d"
        overlays.mkdir(exist_ok=True)
        (overlays / "gateway.json").write_text(json.dumps(config))
        self.env["MY_GATEWAY_KEY"] = "example-test-key"
        self.server.models = [{"id": "my-model", "context_window": 32768,
                               "max_tokens": 4096, "capabilities": {"tools": False}}]
        result = self.invoke("--app", "agent", "--model", "my-gateway/my-model",
                             "-p", "/status --runtime --json")
        model = json.loads(result.stdout)["model"]
        self.assertEqual(model["api"], "openai-responses")
        self.assertEqual(model["contextWindow"], 128000)
        self.assertEqual(model["maxTokens"], 8192)
        self.assertEqual(model["profile"]["thinkingLevels"], ["off", "low", "medium", "high"])
        self.assertIs(model["profile"]["tools"], True)
        self.assertIs(model["profile"]["imageInput"], True)
        self.assertEqual(self.server.gets, [("/v1/models", "Bearer example-test-key")])
        self.assertFalse(self.server.requests)

    def test_id_only_catalog_preserves_unknowns_and_does_not_prefer_an_old_default(self):
        self.server.models = [{"id": "qwen3-sparse-account-only"},
                              {"id": "not-chat", "type": "embedding"}]
        listing = self.invoke("--list-models").stdout
        model_line, = [row for row in listing.splitlines() if "qwen3-sparse-account-only" in row]
        self.assertEqual(model_line.split()[2:], ["?", "~4.1K", "?", "?"])
        self.assertNotIn("not-chat", listing)
        self.assertNotIn("fresh-a", listing)
        missing = self.invoke("--app", "agent", "-p", "/status --runtime --json", ok=False)
        self.assertNotEqual(missing.returncode, 0)
        self.assertIn('找不到模型 "fresh-a"（provider "fixture"）', missing.stderr)
        self.assertIn("可用的有：qwen3-sparse-account-only", missing.stderr)
        command = ["--app", "agent", "--model", "fixture/qwen3-sparse-account-only",
                   "-p", "/status --runtime --json"]
        model = json.loads(self.invoke(*command).stdout)["model"]
        self.assertEqual(model["id"], "qwen3-sparse-account-only")
        self.assertIsNone(model["reasoning"])
        self.assertIsNone(model["profile"]["tools"])
        self.assertEqual(model["profile"]["origins"]["imageInput"], "unknown")
        self.assertIsNone(model["contextWindow"])
        self.assertEqual(model["profile"]["origins"]["contextWindow"], "unknown")
        self.assertEqual(model["maxTokens"], 4096)
        self.assertEqual(model["profile"]["origins"]["maxTokens"], "local")
        self.assertEqual(model["profile"]["gateway"]["declared"], {})
        cached = json.loads(self.invoke("--offline", *command).stdout)["model"]
        self.assertTrue(cached["profile"]["gateway"]["cached"])
        self.assertEqual(cached["id"], model["id"])
        self.assertIsNone(cached["contextWindow"])
        self.assertEqual(cached["profile"]["origins"]["contextWindow"], "unknown")
        self.assertFalse(self.server.requests)

    def test_declared_and_manually_overridden_protocols_reach_the_right_endpoints(self):
        self.provider.pop("api")
        self.server.models[0]["supported_endpoints"] = ["/v1/responses"]
        self.config.write_text(json.dumps({"providers": {"fixture": self.provider}}))
        args = ["--app", "agent", "--model", "fixture/fresh-a", "--thinking", "high",
                "-p", "say hello"]
        reply = self.invoke(*args)
        self.assertIn("RESPONSES-OK", reply.stdout)
        self.assertEqual(self.server.posts, ["/v1/responses"])
        self.assertEqual(self.server.requests[0]["reasoning"]["effort"], "high")
        self.assertIn("input", self.server.requests[0])
        self.provider["models"]["fresh-a"]["api"] = "openai-completions"
        self.config.write_text(json.dumps({"providers": {"fixture": self.provider}}))
        reply = self.invoke(*args)
        self.assertIn("CATALOG-REPLY-2", reply.stdout)
        self.assertEqual(self.server.posts, ["/v1/responses", "/v1/chat/completions"])
        self.assertEqual(self.server.requests[-1]["reasoning_effort"], "high")
        self.assertIn("messages", self.server.requests[-1])

    def test_disabling_reasoning_explains_the_only_remaining_level(self):
        self.provider["models"]["fresh-a"] = dict(mode="override", capabilities=dict(reasoning=False))
        self.config.write_text(json.dumps({"providers": {"fixture": self.provider}}))
        result = self.invoke("--app", "agent", "-p", "/status --runtime --json")
        model = json.loads(result.stdout)["model"]
        self.assertIs(model["reasoning"], False)
        profile = model["profile"]
        self.assertEqual(profile["thinkingLevels"], ["off"])
        self.assertEqual(profile["origins"]["thinkingLevels"], "configured")
        self.assertEqual(profile["gateway"]["declared"]["thinkingLevels"], ["off", "low", "high"])
        self.assertFalse(self.requests)

    def test_runtime_distinguishes_user_limits_and_declared_limits(self):
        command = ["--app", "agent", "-p", "/status --runtime --json"]
        data = json.loads(self.invoke(*command).stdout)
        model = data["model"]
        self.assertEqual(model["id"], "fresh-a")
        self.assertEqual(model["contextWindow"], 49152)
        self.assertEqual(model["maxTokens"], 7000)
        profile = model["profile"]
        self.assertEqual(profile["origins"]["contextWindow"], "configured")
        self.assertEqual(profile["origins"]["maxTokens"], "gateway")
        self.assertEqual(profile["gateway"]["declared"]["contextWindow"], 65536)
        self.assertFalse(profile["gateway"]["cached"])
        self.assertEqual(profile["thinkingLevels"], ["off", "high"])
        self.assertIsNone(profile["observed"])
        offline = json.loads(self.invoke("--offline", *command).stdout)
        self.assertTrue(offline["model"]["profile"]["gateway"]["cached"])
        self.assertEqual(len(self.server.gets), 1)
        self.assertFalse(self.server.requests)

    def test_temporary_key_is_bound_before_resolution_and_only_to_the_named_channel(self):
        inline = "temporary-model-test-key"
        other = dict(self.provider, apiKey="other-channel-key")
        self.provider.pop("apiKey")
        for idx, args in enumerate((["--provider", "fixture", "--model", "fresh-a"],
                                    ["--model", "fixture/fresh-b"])):
            if idx:
                self.provider["apiKey"] = "stored-test-key"
            self.config.write_text(json.dumps({"providers": {"fixture": self.provider, "other": other}}))
            result = self.invoke("--app", "agent", "--api-key", inline, *args,
                                 "-p", "/status --runtime --json")
            self.assertEqual(json.loads(result.stdout)["model"]["id"], self.server.models[idx]["id"])
            self.assertEqual(self.server.gets, [("/v1/models", f"Bearer {inline}")] * (idx + 1))
        for path in (self.root / "agent").rglob("*"):
            if path.is_file():
                self.assertNotIn(inline.encode(), path.read_bytes(), path)
        self.assertFalse(self.server.requests)

    def test_ambiguous_model_does_not_send_the_inline_key_to_another_account(self):
        # "fixture/fresh-a" is both a qualified model and another provider's literal ID.
        self.provider.pop("apiKey")
        other = dict(self.provider, apiKey="other-test-key",
                     baseUrl=self.provider["baseUrl"].replace("/v1", "/other/v1"),
                     models={"fixture/fresh-a": {"mode": "define", "contextWindow": 12288,
                                                 "maxTokens": 4096}})
        self.config.write_text(json.dumps({"providers": {"fixture": self.provider, "other": other}}))
        key = ["--api-key", "temporary-test-key"]
        status = ["--app", "agent", "-p", "/status --runtime --json"]
        missing = self.invoke(*key, "--list-models", ok=False)
        self.assertNotEqual(missing.returncode, 0)
        self.assertIn("--provider", missing.stderr)
        for model in ("fixture/fresh-a", "fixture/fresh-a:high"):
            conflict = self.invoke(*key, "--model", model, *status, ok=False)
            self.assertNotEqual(conflict.returncode, 0)
            self.assertIn("--provider", conflict.stderr)
        self.assertFalse(self.server.gets)
        listing = self.invoke(*key, "--provider", "FIXTURE", "--list-models")
        self.assertIn("fresh-a", listing.stdout)
        self.assertNotIn("other", listing.stdout)
        info = self.invoke(*key, "--provider", "fixture", "--model", "fresh-a", *status)
        self.assertEqual(json.loads(info.stdout)["model"]["provider"], "fixture")
        self.assertEqual(self.server.gets, [("/v1/models", "Bearer temporary-test-key")] * 2)
        self.assertFalse(self.server.requests)

    def test_inline_cache_never_crosses_accounts_even_when_offline(self):
        self.provider = {"baseUrl": self.provider["baseUrl"]}
        self.config.write_text(json.dumps({"providers": {"fixture": self.provider}}))
        provider = ["--provider", "fixture"]
        command = ["--app", "agent", "--model", "fixture/fresh-a",
                   "-p", "/status --runtime --json"]
        key = ["--api-key", "temporary-test-key"]
        result = self.invoke("--api-key-stdin", *provider, "--list-models", stdin=key[1] + "\n")
        self.assertNotIn("Error:", result.stderr)
        self.assertIn("fresh-a", result.stdout)
        cached = json.loads(self.invoke("--offline", *key, *command).stdout)
        self.assertTrue(cached["model"]["profile"]["gateway"]["cached"])
        self.assertNotIn("fresh-a", self.invoke("--offline", "--api-key", "another-test-key",
                                              *provider, "--list-models").stdout)
        self.assertNotIn("fresh-a", self.invoke("--offline", "--list-models").stdout)
        self.assertEqual(self.server.gets, [("/v1/models", "Bearer temporary-test-key")])
        self.assertFalse(self.server.requests)

    def test_do_not_fabricate_metadata_for_removed_model(self):
        result = self.invoke("--app", "agent", "--model", "fixture/gone-xz",
                             "-p", "/status --runtime --json", ok=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("account catalog", result.stderr)
        self.assertFalse(self.server.requests)


class Online(mouse.Mouse):
    def start(self):
        configure(self)
        self.launch()

    def launch(self):
        self.master, slave = pty.openpty()
        self.addCleanup(os.close, self.master)
        self.size(34, 120)
        self.proc = subprocess.Popen([self.cli[0], *self.args], env=self.env, cwd=self.root,
                                     stdin=slave, stdout=slave, stderr=slave, start_new_session=True)
        os.close(slave)
        self.addCleanup(self.terminate)
        self.output = b""
        self.expect_startup()

    def update(self):
        self.server.models.insert(0, {"id": "fresh-c", "context_length": 128000})
        self.server.delay = True


class RestartCatalog(Online):
    def start(self):
        configure(self)
        CatalogCli.invoke(self, "--list-models")
        self.assertEqual(len(self.server.gets), 1)
        self.server.gets.clear()

    def test_reopen_uses_recent_account_cache_and_picker_revalidates(self):
        self.update()
        self.launch()
        self.assertFalse(self.server.gets)
        self.send("/model", "fresh-b")
        self.assertTrue(self.server.entered.wait(timeout=5))
        self.server.release.set()
        self.expect("fresh-c")
        self.key("\x1b", "Enter 发送")
        self.assertEqual(self.server.gets, [("/v1/models", "Bearer test-key")])
        self.assertFalse(self.requests)
        self.quit()

    def test_work_startup_still_fetches_new_channels(self):
        self.args = ["work"]
        other = dict(self.provider, apiKey="new-test-key")
        self.config.write_text(json.dumps({"providers": {"fixture": self.provider, "other": other}}))
        self.launch()
        self.assertEqual(self.server.gets, [("/v1/models", "Bearer new-test-key")])
        self.assertFalse(self.requests)
        self.quit()

    def test_old_cache_is_revalidated_before_startup(self):
        path = self.root / "agent" / "models-store.json"
        entries = json.loads(path.read_text())
        for entry in entries.values():
            entry["checkedAt"] = 1
        path.write_text(json.dumps(entries))
        self.launch()
        self.assertEqual(self.server.gets, [("/v1/models", "Bearer test-key")])
        self.assertFalse(self.requests)
        self.quit()


class AgentCatalog(Online):
    def complete(self, prompt, number):
        self.send(prompt, f"CATALOG-REPLY-{number}")
        if not any("Enter 发送" in row for row in self.rows().values()):
            self.expect("Enter 发送")

    def test_background_refresh_selection_effort_and_real_response(self):
        self.send("/model", "fresh-b")
        self.assertEqual(len(self.server.gets), 1)
        self.key("\x1b[B", "fresh-b")
        self.update()
        self.point("Ctrl+R 刷新", "正在刷新模型目录")
        self.assertTrue(self.server.entered.wait(timeout=5))
        self.key("fresh", "1 / 2")
        self.key("\x1b[B", "2 / 2")
        self.server.release.set()
        self.expect("3 / 3")
        self.point("fresh-b", "切换模型报价")
        self.point("Enter 确认切换", "已切换至")
        self.assertFalse(self.requests)
        self.complete("hello fixture", 1)
        self.assertEqual(self.requests[0]["model"], "fresh-b")
        self.assertNotIn("tools", self.requests[0])
        view = self.send("/model info", "观测峰值")
        self.assertIn("输入 11", view)
        self.assertIn("输出 2", view)
        self.assertIn("32768", view)
        self.send("/model fixture/fresh-a", "切换模型报价")
        self.key("\r", "已切换至")
        self.send("/effort high", "推理强度已调整为 high")
        self.complete("check effort", 2)
        self.assertEqual(self.requests[-1].get("reasoning_effort"), "high")
        self.assertEqual(len(self.requests), 2)
        view = self.send("/model info", "已观测到推理输出")
        self.assertIn("请求过的档位   high", view)
        self.quit()

    def test_manual_refresh_picks_up_local_changes_without_switching_active_parameters(self):
        self.provider["models"]["fresh-a"]["contextWindow"] = 43000
        self.config.write_text(json.dumps({"providers": {"fixture": self.provider}}))
        self.send("/model refresh fixture", "已刷新 1 个渠道")
        self.key("\x1b", "Enter 发送")
        view = self.send("/model info", "目录参数已有更新")
        self.assertIn("49152", view)
        self.send("/model fixture/fresh-a", "已切换至")
        view = self.send("/model info", "43000")
        self.assertIn("远端声明   上下文 65536", view)
        self.assertEqual(len(self.server.gets), 2)
        self.assertFalse(self.requests)
        self.quit()

    def test_targeted_refresh_reads_a_new_channel_before_validating_its_name(self):
        folder = self.config.parent / "models.d"
        folder.mkdir(exist_ok=True)
        channel = dict(baseUrl=self.provider["baseUrl"], apiKey="new-test-key")
        (folder / "another.json").write_text(json.dumps({"providers": {"another": channel}}))
        self.server.models = [dict(id="only-new", context_length=20000)]
        self.send("/model refresh another", "only-new")
        self.assertEqual(self.server.gets, [("/v1/models", "Bearer test-key"),
                                            ("/v1/models", "Bearer new-test-key")])
        self.key("\x1b", "Enter 发送")
        self.send("/model info another/only-new", "20000")
        self.assertFalse(self.requests)
        self.quit()

    def test_empty_picker_can_refresh_with_the_mouse(self):
        self.server.models.clear()
        self.send("/model refresh", "尚无可用模型")
        self.server.models = [{"id": "visible-again"}]
        self.point("Ctrl+R 刷新", "visible-again")
        self.point("visible-again", "切换模型报价")
        self.key("\r", "已切换至")
        self.assertEqual(len(self.server.gets), 3)
        self.assertFalse(self.requests)
        self.quit()

    def test_details_are_reachable_without_a_model_request(self):
        self.send("/model", "fresh-b")
        view = self.point("Ctrl+O 详情", "最大输出")
        self.assertIn("49152", view)
        self.assertIn("远端声明   上下文 65536", view)
        self.assertIn("off / high", view)
        self.assertIn("工具调用   未知", view)
        self.assertNotIn("未知  ·  未知", view)
        self.assertFalse(self.requests)
        self.quit()

    def test_switch_quote_can_cancel_without_contacting_the_candidate(self):
        view = self.send("/model fixture/fresh-b", "切换模型报价")
        self.assertIn("无法估算", view)
        self.assertIn("余 1 轮", view)
        self.assertIn("余 3 轮", view)
        self.assertIn("余 5 轮", view)
        self.assertFalse(self.requests)
        self.key("\x1b", "已取消切换")
        self.complete("still use original", 1)
        self.assertEqual(self.requests[-1]["model"], "fresh-a")
        calls_before = len(self.requests)
        self.send("/model fixture/fresh-b", "切换模型报价")
        self.key("\r", "已切换至 fixture/fresh-b")
        self.assertEqual(len(self.requests), calls_before)
        self.complete("now use candidate", 2)
        self.assertEqual(self.requests[-1]["model"], "fresh-b")
        self.quit()


class WorkCatalog(Online):
    args = ["work"]

    def test_effort_uses_only_the_selected_models_levels(self):
        self.key("/effort", "调整推理强度")
        self.key("\r", "› 思考强度")
        text = "\n".join(self.rows().values())
        self.assertIn("off", text)
        self.assertIn("high", text)
        self.assertNotIn("medium", text)
        self.point("high", "› high")
        self.key("\r", "推理强度 high")
        self.key("/effort medium", "/effort medium")
        self.key("\r", "当前模型不支持该强度")
        self.key("/model info", "/model info")
        self.key("\r", "当前档位   high")
        self.assertFalse(self.requests)
        self.quit()

    def test_compact_view_keeps_details_clickable(self):
        self.size(15, 53)
        self.expect("个人工作台")
        self.key("/model", "选择对话模型")
        self.key("\r", "fresh-b")
        self.locate("Ctrl+R 刷新")
        self.point("Ctrl+O 详情", "模型详情")
        details = "\n".join(self.rows().values())
        self.assertIn("49152", details)
        self.assertNotIn("未知  ·  未知", details)
        self.key("\x1b", "fresh-b")
        self.key("\x1b", "和管家聊聊")
        self.assertFalse(self.requests)
        self.quit()

    def test_click_to_inspect_refresh_and_switch(self):
        self.key("/model", "选择对话模型")
        self.key("\r", "fresh-b")
        self.point("Ctrl+O 详情", "模型详情")
        self.assertIn("49152", "\n".join(self.rows().values()))
        self.key("\x1b", "fresh-b")
        self.update()
        self.point("Ctrl+R 刷新", "正在刷新模型目录")
        self.assertTrue(self.server.entered.wait(timeout=5))
        self.key("\x1b[B", "› fresh-b")
        self.server.release.set()
        self.expect("fresh-c")
        self.key("\r", "切换模型报价")
        self.key("\r", "已切换至 fixture/fresh-b")
        self.key("/model info", "/model info")
        self.key("\r", "32768")
        self.assertFalse(self.requests)
        self.quit()


if __name__ == "__main__":
    unittest.main()

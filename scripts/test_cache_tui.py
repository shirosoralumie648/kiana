#!/usr/bin/env python3
"""Exercise cache telemetry and plan-mode request prefixes through a real PTY.

The only provider is a loopback server with deterministic usage.
"""
import json
import unittest
import test_agent_tui as agent
import test_resource_panels_tui as panels
import test_work_team_tui as work


class CacheProvider(agent.Model):
    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["content-length"])))
        self.server.requests.append(request)
        turn = len(self.server.requests)
        # 5 prompts of 1000 tokens, with 0/200/400/600/800 cached.
        # The expected cumulative rate is 2000/5000 = 40%, latest read 800.
        cached = min((turn - 1) * 200, 800)
        self.server.reported.append((1000, cached))
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        chunk = dict(id=f"cache-{turn}", model="local-test", created=0,
                     object="chat.completion.chunk",
                     choices=[dict(index=0, delta={"role": "assistant", "content": f"缓存测试回复{turn}"},
                                   finish_reason="stop")],
                     usage={"prompt_tokens": 1000, "completion_tokens": 40, "total_tokens": 1040,
                            "prompt_tokens_details": {"cached_tokens": cached}})
        if getattr(self.server, "missing_cache_turn", None) == turn:
            del chunk["usage"]["prompt_tokens_details"]
        try:
            self.wfile.write(("data: " + json.dumps(chunk, ensure_ascii=False) + "\n\ndata: [DONE]\n\n").encode())
            self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError):
            pass


class CacheTui(agent.Terminal):
    def launch_agent(self):
        self.server.RequestHandlerClass = CacheProvider
        self.server.reported = []
        super().launch_agent()

    def turn(self, text, number):
        view = self.send(text, f"缓存测试回复{number}")
        if "Esc 停止" in view and "描述任务" not in view:
            self.expect("描述任务")
        self.assertEqual(len(self.requests), number)

    def test_mixed_cache_receipts_keep_unknown_out_of_status_rate(self):
        self.server.missing_cache_turn = 3
        self.turn("首轮", 1)
        self.turn("第二轮", 2)
        self.turn("未报告缓存读取", 3)
        status = self.send("/status", "会话编号")
        status = status[status.rfind("会话编号"):]
        self.assertRegex(status, r"缓存[^\n]*10(?:\.0+)?\s*%")
        self.assertIn("1 次请求未报告", status)
        self.assertNotIn("多花", status)
        self.assertEqual(len(self.requests), 3)
        self.quit()

    def test_permission_note_is_hidden_after_resume(self):
        self.turn("恢复前用户消息", 1)
        self.key("\x1b[Z", "已切到改文件不问")
        self.turn("权限变化后的用户消息", 2)
        before = self.requests[-1]["messages"]
        self.assertIn("Session context changed", json.dumps(before))
        self.quit()
        files = list((self.root / "agent" / "sessions").rglob("*.jsonl"))
        self.assertEqual(len(files), 1)
        records = [json.loads(line) for line in files[0].read_text().splitlines()]
        self.assertTrue(any(entry.get("type") == "custom_message"
                            and entry.get("customType") == "kiana.prompt.note.v1"
                            and entry.get("display") is False for entry in records))

        self.args = ["--app", "agent", "-c"]
        agent.Terminal.launch_agent(self)
        self.assertNotIn(b"Session context changed", self.output)
        self.turn("恢复后的用户消息", 3)
        after = self.requests[-1]["messages"]
        self.assertEqual(before, after[:len(before)])
        self.assertNotIn(b"Session context changed", self.output)
        self.quit()

    def test_five_turn_cache_usage_and_plan_mode_prefix(self):
        self.turn("缓存基线消息", 1)
        self.send("/plan", "计划模式已开启")
        self.turn("计划模式中的消息", 2)
        self.send("/plan off", "已退出计划模式")
        self.turn("退出计划后的消息", 3)
        self.turn("缓存第四轮", 4)
        self.turn("缓存第五轮", 5)

        self.assertIn("You are in plan mode.", json.dumps(self.requests[1]["messages"]))
        self.assertIn("Plan mode is off.", json.dumps(self.requests[2]["messages"]))
        self.assertEqual(self.server.reported, [(1000, 0), (1000, 200), (1000, 400),
                                                 (1000, 600), (1000, 800)])
        keys = [request.get("prompt_cache_key") for request in self.requests]
        self.assertTrue(keys[0], "OpenAI-compatible localhost provider received no cache key")
        self.assertTrue(all(key == keys[0] for key in keys), "cache key changed within a session")
        files = list((self.root / "agent" / "sessions").rglob("*.jsonl"))
        self.assertEqual(len(files), 1)
        header = json.loads(files[0].read_text().splitlines()[0])
        self.assertEqual(keys[0], header["id"])

        for before, after in zip(self.requests[:2], self.requests[1:3]):
            old = before["messages"]
            new = after["messages"]
            system = [m for m in old if m.get("role") in ("system", "developer")]
            next_system = [m for m in new if m.get("role") in ("system", "developer")]
            self.assertEqual(system, next_system, "plan toggle changed the system prompt")
            self.assertEqual(old, new[:len(old)], "plan toggle rewrote the existing message prefix")
            self.assertGreater(len(new), len(old))

        usage = self.send("/usage", "缓存命中")
        self.assertNotIn("Cache hit rate", usage)
        usage = usage.replace(",", "")
        self.assertIn("2000", usage, "usage must show the accumulated cached tokens")
        self.assertRegex(usage, r"40(?:\.0+)?\s*%")

        context = self.send("/context", "下次请求估算")
        context = context[context.rfind("下次请求估算"):].replace(",", "")
        self.assertRegex(context, r"(?:最近|本次|上次|最后)[^\n]*800|缓存[^\n]*800")
        status = self.send("/status", "会话编号")
        status = status[status.rfind("会话编号"):]
        self.assertRegex(status, r"缓存[^\n]*40(?:\.0+)?\s*%")
        self.assertEqual(len(self.requests), 5, "local reports unexpectedly called the provider")
        self.quit()


class PlanProvider(agent.Model):
    def do_POST(self):
        self.server.requests.append(json.loads(self.rfile.read(int(self.headers["content-length"]))))
        n = len(self.server.requests)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        if n <= 3:
            args = {"plan": [{"step": f"PLAN_REVISION_{n}", "status": "in_progress"}]}
            self.chunk({"tool_calls": [{"index": 0, "id": f"plan-{n}", "type": "function",
                                        "function": {"name": "update_plan",
                                                     "arguments": json.dumps(args)}}]}, "tool_calls")
        else:
            self.chunk({"content": "PLAN_DONE"}, "stop")
        self.wfile.write(b"data: [DONE]\n\n")


class PlanUpdates(agent.Terminal):
    def launch_agent(self):
        self.server.RequestHandlerClass = PlanProvider
        super().launch_agent()

    def test_three_updates_preserve_sent_messages(self):
        self.send("/plan", "计划模式已开启")
        self.send("更新计划三次", "PLAN_DONE")
        self.assertEqual(len(self.requests), 4)
        for n, (before, after) in enumerate(zip(self.requests, self.requests[1:]), 1):
            self.assertEqual(before.get("tools"), after.get("tools"))
            messages = after["messages"]
            self.assertEqual(before["messages"], messages[:len(before["messages"])])
            self.assertFalse(any("PLAN_REVISION" in str(message) for message in messages
                                 if message["role"] in ("system", "developer")))
            self.assertTrue(any("<plan-state " in str(message) and f"PLAN_REVISION_{n}" in str(message)
                                for message in messages if message["role"] == "user"))
        self.quit()


class HomeCache(unittest.TestCase):
    setUp = work.Desk.setUp
    size = work.Desk.size
    press = work.Desk.press
    terminate = work.Desk.terminate
    expect = work.Desk.expect
    key = work.Desk.key
    quit = work.Desk.quit

    def start(self):
        self.server.RequestHandlerClass = CacheProvider
        self.server.reported = []
        work.Desk.start(self)

    def test_unchanged_home_is_sent_once(self):
        for n in range(1, 4):
            prompt = f"工作沟通第{n}轮"
            self.key(f"\x1b[200~{prompt}\x1b[201~", prompt)
            answer = f"缓存测试回复{n}"
            view = self.key("\r", answer)
            if "Enter 发送" not in view[view.rfind(answer):]:
                self.expect("Enter 发送")
        self.assertEqual(len(self.requests), 3)
        for n, request in enumerate(self.requests):
            messages = request["messages"]
            body = json.dumps(messages, ensure_ascii=False)
            self.assertEqual(body.count("<pm-home "), 1)
            self.assertNotIn("<pm-home-delta", body)
            if n:
                previous = self.requests[n - 1]["messages"]
                self.assertEqual(previous, messages[:len(previous)])
        self.quit()


class DynamicCache(panels.ResourceFixture):
    """Tool schemas must still reflect the current allowlist after a switch."""
    def setup_resources(self):
        self.server.RequestHandlerClass = CacheProvider
        self.server.reported = []
        panels.put_skill(self.profile, "foo")
        self.file.write_text(json.dumps(dict(mcpServers=dict(lab=self.config))))

    def capture(self, n):
        view = self.send(f"第{n}轮测试", f"缓存测试回复{n}")
        if "Esc 停止" in view and "描述任务" not in view:
            self.expect("描述任务")
        self.assertEqual(len(self.requests), n)
        return {t["function"]["name"] for t in self.requests[-1].get("tools", [])}

    def verify_prefix(self):
        for a, b in zip(self.requests, self.requests[1:]):
            self.assertEqual(a["messages"], b["messages"][:len(a["messages"])])

    def test_permissions_keep_prefix(self):
        self.capture(1)
        self.key("\x1b[Z", "已切到改文件不问")
        self.capture(2)
        self.key("\x1b[Z", "已切到只读")
        self.capture(3)
        self.verify_prefix()
        self.quit()

    def test_skill_toggle_keeps_prefix(self):
        self.capture(1)
        self.send("/skills", "/skill:foo")
        self.key("\x14", "已停用")
        self.key(panels.ESC, "Ctrl+P 命令")
        self.capture(2)
        self.send("/skills", "已停用")
        self.key("\x14", "已启用")
        self.key(panels.ESC, "Ctrl+P 命令")
        self.capture(3)
        self.verify_prefix()
        self.quit()

    def test_server_toggle_keeps_messages_and_updates_live_tools(self):
        self.assertIn("mcp__lab__echo", self.capture(1))
        for n, notice in [(2, "已停用"), (3, "已连接")]:
            self.send("/mcp", "lab")
            self.key("\r", "重连" if n == 2 else "恢复连接")
            self.key((panels.DOWN if n == 2 else "") + "\r", notice)
            self.key(panels.ESC, "MCP 服务器")
            self.key(panels.ESC, "Ctrl+P 命令")
            self.assertEqual("mcp__lab__echo" in self.capture(n), n == 3)
        self.verify_prefix()
        self.quit()


if __name__ == "__main__":
    unittest.main()

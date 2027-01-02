#!/usr/bin/env python3
"""Local transport errors and scoped approvals through the actual Agent terminal."""
import json
import shutil
import socket
import subprocess
import sys
import time
import threading
from http.server import ThreadingHTTPServer
import unittest

import test_agent_tui as agent
import test_terminal_mouse as mouse


def has_isolation():
    if sys.platform != "linux" or not shutil.which("bwrap"):
        return False
    return subprocess.run(["bwrap", "--ro-bind", "/", "/", "--unshare-net", "true"],
                          timeout=5, capture_output=True).returncode == 0


ISOLATION = has_isolation()


def network_results(messages):
    # Faults ends each network turn with a text reply. A permission change
    # may append a role=user prompt snapshot note after the tool result.
    results = []
    for message in reversed(messages):
        if message["role"] == "assistant" and not message.get("tool_calls"):
            break
        if message["role"] == "tool":
            results.append(message)
    return results[::-1]


class NetworkTurnTests(unittest.TestCase):
    def test_permission_note_does_not_repeat_command_or_hide_next_prompt(self):
        note = ("Session context changed (the earlier system prompt and messages are unchanged):\n\n"
                "System section environment changed:\nApproved network domains (permission grants): alpha.example.invalid")
        update = {"role": "user", "content": [{"type": "text", "text": note}]}
        result = {"role": "tool", "tool_call_id": "network-1", "content": "RECORDED"}
        messages = [{"role": "user", "content": "首次询问"},
                    {"role": "assistant", "tool_calls": [{"id": "network-1"}]}, result]
        self.assertEqual(network_results(messages), [result])
        messages.append(update)
        self.assertEqual(network_results(messages), [result])
        # A human may submit the very same text after the completed answer.
        messages.extend([{"role": "assistant", "content": "处理完毕1"}, update])
        self.assertEqual(network_results(messages), [])
        refused = {"role": "tool", "tool_call_id": "network-2", "content": "保持拒绝"}
        messages.extend([{"role": "assistant", "tool_calls": [{"id": "network-2"}]}, refused])
        self.assertEqual(network_results(messages), [refused])
        # Keep duplicate receipts visible to the exact ID assertion.
        self.assertEqual(network_results(messages + [refused]), [refused, refused])


class Faults(agent.Model):
    def do_GET(self):
        self.server.urls.append(self.path)
        self.send_response(200)
        self.end_headers()
        self.wfile.write(b"LOOPBACK_OK")

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["content-length"])))
        self.server.requests.append(request)
        if self.server.status:
            self.send_response(self.server.status)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(b'{"message":"PROVIDER_DETAIL","type":"server_error"}')
            return
        messages = request["messages"]
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        if self.server.action == "mock_curl":
            results = network_results(messages)
        else:
            _, results = agent.current_turn(messages)
        if results:
            self.chunk({"content": f"处理完毕{self.server.index}"}, "stop")
        else:
            self.server.index += 1
            if self.server.action == "curl":
                url = f"http://127.0.0.1:{self.server.server_port}/check{self.server.index}"
                self.tool("bash", {"command": f"curl -s --max-time 3 {url}"})
            elif self.server.action == "mock_curl":
                self.tool("bash", {"command": f"./curl https://{self.server.host}/fixture"},
                          call_id=f"network-{self.server.index}")
            elif self.server.action == "write":
                self.tool("write", {"path": "same.txt", "content": f"revision{self.server.index}"})
            elif self.server.action == "path":
                self.tool("bash", {"command": f"touch {self.server.target}"})
            else:
                self.tool("edit", dict(path="README.md", edits=[
                    dict(oldText="MISSING_ORIGINAL", newText="DO_NOT_SHOW_AS_APPLIED")]))
        self.wfile.write(b"data: [DONE]\n\n")


class DisplayModel(agent.Model):
    def do_POST(self):
        req = json.loads(self.rfile.read(int(self.headers["content-length"])))
        self.server.requests.append(req)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        if "DELAY_BELL" in str(req["messages"]):
            self.chunk({"content": "正在等待定时回复\n"})
            time.sleep(15)
        self.chunk({"content": "\n".join(f"ROW-{i:02}" for i in range(50))}, "stop")
        self.wfile.write(b"data: [DONE]\n\n")


class Display(mouse.Mouse):
    width = 80
    height = 24

    def launch_agent(self):
        self.server.RequestHandlerClass = DisplayModel
        self.models = self.root / "agent" / "models.json"
        self.settings = self.root / "agent" / "settings.json"
        super().launch_agent()

    def reply(self, text, timeout=6):
        self.press("\x1b[200~" + text + "\x1b[201~\r")
        view = self.expect("ROW-49", timeout)
        if "描述任务" not in view.split("ROW-49")[-1]:
            self.expect("描述任务")
        return "\n".join(self.rows().values())

    def test_80_by_24_reserves_twenty_lines_for_content(self):
        frame = self.reply("检查排版")
        self.assertGreaterEqual(frame.count("ROW-"), 20, frame)
        self.assertIn("用了", frame)
        self.assertIn("会话占用", frame)
        self.assertIn("Shift+拖动", frame)
        self.quit()

    def test_unconfigured_limit_and_mouse_opt_out(self):
        self.quit()
        models = json.loads(self.models.read_text())
        for model in models["providers"]["fixture"]["models"]:
            model.pop("contextWindow", None)
        self.models.write_text(json.dumps(models))
        self.settings.write_text(json.dumps({**json.loads(self.settings.read_text()), "ui":{"mouse":"off"}}))
        self.launch_agent()
        frame = "\n".join(self.rows().values())
        self.assertIn("上下文长度未知", frame)
        self.assertIn("恢复点击", frame)
        self.assertIn("contextWindow", self.send("/model info", "contextWindow"))
        self.quit()

    def test_connection_refused_is_fast_then_enter_resends_without_stealing_typed_r(self):
        self.quit()
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            endpoint = sock.getsockname()
            models = json.loads(self.models.read_text())
            models["providers"]["fixture"]["baseUrl"] = f"http://127.0.0.1:{endpoint[1]}/v1"
            self.models.write_text(json.dumps(models))
            self.launch_agent()
            start = time.monotonic()
            label = "ORIGINAL-PROMPT-原文"
            self.send(label, "Enter 重试")
            self.assertLess(time.monotonic() - start, 5)
            self.assertIn("服务拒绝连接", "\n".join(self.rows().values()))
        server = ThreadingHTTPServer(endpoint, DisplayModel)
        server.requests = []
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        self.key("run tests", "run tests")
        self.assertFalse(server.requests)
        self.key("\x15\r", "ROW-49")
        self.assertEqual(len(server.requests), 1)
        self.assertIn(label, str(server.requests[0]["messages"][-1]))
        self.quit()

    def test_background_focus_notifies_once_and_off_is_silent(self):
        self.press("\x1b[O")
        self.reply("后台回复")
        self.assertEqual(self.output.count(b"\x07"), 1)
        self.quit()
        self.settings.write_text(json.dumps({**json.loads(self.settings.read_text()), "ui":{"notify":"off"}}))
        self.launch_agent()
        self.press("\x1b[O")
        self.reply("关闭通知")
        self.assertNotIn(b"\x07", self.output)
        self.quit()

    def test_a_fifteen_second_turn_rings_once(self):
        self.reply("DELAY_BELL", 24)
        self.assertEqual(self.output.count(b"\x07"), 1)
        self.quit()


class Errors(agent.Terminal):
    args = ["--app", "agent", "--permission-mode", "workspace"]

    def launch_agent(self):
        self.server.RequestHandlerClass = Faults
        self.server.status = self.server.index = 0
        self.server.action = ""
        self.server.urls = []
        settings = self.root / "agent" / "settings.json"
        data = json.loads(settings.read_text())
        data["retry"] = {"maxRetries": 1, "baseDelayMs": 480, "provider": {"maxRetries": 0}}
        settings.write_text(json.dumps(data))
        if self._testMethodName == "test_write_path":
            self.env["KIANA_CONTINUITY"] = "1"
            self.env["KIANA_CONTINUITY_BACKGROUND"] = "1"
        if self._testMethodName == "test_session_file":
            self.args = ["--app", "agent", "--permission-mode", "default"]
        if self._testMethodName != "test_connect_timeout":
            super().launch_agent()

    def plain(self):
        return subprocess.run([*self.cli[:2], "-p", "prompt"], env=self.env, cwd=self.project,
                              text=True, capture_output=True, timeout=16, stdin=subprocess.DEVNULL)

    def fault(self, status, label):
        self.server.status = status
        result = self.plain()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(label, result.stderr)
        self.assertIn("PROVIDER_DETAIL", result.stderr)
        self.assertLess(result.stderr.index(label), result.stderr.index("PROVIDER_DETAIL"))
        if status >= 500 or status == 429:
            self.assertIn("正在第 1 次重试", result.stderr)
            self.send("测试", "正在第 1 次重试")
            self.expect("错误详情")
        else:
            self.send("测试", "错误详情")
        self.assertIn(label, self.output.decode(errors="replace"))
        self.assertNotIn("PROVIDER_DETAIL", self.output.decode(errors="replace"))
        self.key("\x0f", "PROVIDER_DETAIL")
        self.quit()

    def test_401(self):
        self.fault(401, "密钥无效或没有权限")

    def test_403(self):
        self.fault(403, "密钥无效或没有权限")

    def test_404(self):
        self.fault(404, "这个模型在上游不存在")

    def test_429(self):
        self.fault(429, "上游限流")

    def test_500(self):
        self.fault(500, "上游服务出错")

    def test_connect_timeout(self):
        # A loopback listener which never completes the TLS handshake.
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            sock.listen(5)
            url = f"https://127.0.0.1:{sock.getsockname()[1]}"
            path = self.root / "agent" / "models.json"
            models = json.loads(path.read_text())
            models["providers"]["fixture"]["baseUrl"] = url + "/v1"
            path.write_text(json.dumps(models))
            self.env["KIANA_HTTP_CONNECT_TIMEOUT_MS"] = "240"
            start = time.monotonic()
            result = self.plain()
            self.assertLess(time.monotonic() - start, 5)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("请求超时", result.stderr)
            self.assertIn(url, result.stderr)
            self.assertIn("代理", result.stderr)

    def test_edit(self):
        self.send("编辑", "处理完毕1")
        view = self.output.decode(errors="replace")
        self.assertIn("没有写入", view)
        self.assertNotIn("+DO_NOT_SHOW_AS_APPLIED", view)
        self.assertEqual((self.project / "README.md").read_text(), "LOCAL_READ_RESULT\n")
        self.quit()

    def finished(self, key, number):
        label = f"处理完毕{number}"
        self.wait_for_composer(self.approve(key, label), label)

    def wait_for_composer(self, view, label):
        # The final content delta precedes agent_end. Wait for the idle
        # composer before sending a new request, not a steering message.
        if "描述任务" not in view.split(label, 1)[-1]:
            self.expect("描述任务")

    def test_session_file(self):
        self.server.action = "write"
        self.send("第一次", "本会话都允许")
        self.finished("2", 1)
        label = "处理完毕2"
        self.wait_for_composer(self.send("第二次", label), label)
        self.assertEqual((self.project / "same.txt").read_text(), "revision2")
        self.send("/permissions", "本会话已允许 1 项")
        self.quit_after_dialog()

    def quit_after_dialog(self):
        # A queued repaint of the permissions dialog also has the app title.
        view = self.key("\x1b", "描述任务")
        self.assertIn("Kiana Agent", view)
        self.quit()

    @unittest.skipUnless(ISOLATION and shutil.which("curl"),
                         "requires bubblewrap and curl")
    def test_network(self):
        self.server.action = "curl"
        self.send("一次", "仅允许这一次")
        self.assertIn("批准后本次允许整次联网", self.output.decode(errors="replace"))
        self.assertEqual(self.server.urls, [])
        # 批准一次就能连上，不会先断网失败再问第二张卡。
        self.finished("1", 1)
        self.assertEqual(self.server.urls, ["/check1"])
        # 只管这一次：下一条照样先问，拒绝就不联网。
        self.send("二次", "仅允许这一次")
        view = self.key("\x1b", "本轮已停止")
        if "描述任务" not in view:
            self.expect("描述任务")
        self.assertEqual(len(self.requests), 3)
        self.assertEqual(self.server.urls, ["/check1"])
        self.quit()

    @unittest.skipUnless(ISOLATION, "requires bubblewrap")
    def test_write_path(self):
        self.server.action = "path"
        folder = self.root / "sibling"
        folder.mkdir()
        self.server.target = folder / "result"
        self.send("写入", "仅允许这一次")
        try:
            retry_card = self.approve("1", "不允许写入目录")
        except AssertionError as failure:
            # The last screen rows omit tool output. The fake provider receives
            # the command result for this isolated fixture after the tool ends.
            latest_result = next(
                (
                    message.get("content")
                    for request in reversed(self.server.requests)
                    for message in reversed(request["messages"])
                    if message["role"] == "tool"
                ),
                None,
            )
            raise AssertionError(f"{failure}\nFixture tool result: {latest_result!r}") from None
        self.assertIn(f"不允许写入目录 {folder}。", retry_card)
        self.assertFalse(self.server.target.exists())
        self.finished("1", 1)
        self.assertTrue(self.server.target.exists())

        # The first retry grants no permission for the next command in the directory.
        self.server.target = folder / "declined"
        self.send("再次写入", "仅允许这一次")
        self.approve("1", "不允许写入目录")
        self.key("\x1b", "描述任务")
        self.assertFalse(self.server.target.exists())
        self.quit()


@unittest.skipUnless(ISOLATION, "requires bubblewrap for per-site approvals")
class NetworkApprovals(mouse.Mouse):
    """Exercise the approval UI with a private executable that never connects."""

    args = ["--app", "agent", "--permission-mode", "workspace"]
    width, height = 120, 35

    def launch_agent(self):
        self.server.RequestHandlerClass = Faults
        self.server.status = self.server.index = 0
        self.server.action = "mock_curl"
        self.server.host = "alpha.example.invalid"
        settings = self.root / "agent" / "settings.json"
        data = json.loads(settings.read_text())
        data["defaultProjectTrust"] = "always"
        settings.write_text(json.dumps(data))
        fake_curl = self.project / "curl"
        fake_curl.write_text(
            '#!/bin/sh\nprintf "%s\\n" "$*" >> network-invocations.txt && printf "RECORDED %s\\n" "$1"\n'
        )
        fake_curl.chmod(0o700)
        super().launch_agent()

    def invocations(self):
        path = self.project / "network-invocations.txt"
        return path.read_text().splitlines() if path.exists() else []

    def ask(self, prompt, host):
        self.server.host = host
        before = self.invocations()
        view = self.send(prompt, "1 仅这一次")
        self.assertIn(f"2 本会话允许 {host}", view)
        self.assertIn(f"3 这个项目一直允许 {host}", view)
        self.assertIn("4 拒绝并说明原因", view)
        self.assertEqual(self.invocations(), before)

    def finish(self, number, *, scope=None, prompt=None, reason=None):
        before = self.invocations()
        url = f"https://{self.server.host}/fixture"
        label = f"处理完毕{number}"
        if scope:
            # Keep the approval cooldown, then confirm only the painted selection.
            time.sleep(0.45)
            self.key(scope[0], f"› {scope} {self.server.host}")
            self.assertEqual(self.invocations(), before)
        elif reason:
            self.key("4", "填写拒绝理由")
            self.key(reason, reason)
        try:
            view = self.send(prompt, label) if prompt else self.key("\r", label)
        except AssertionError as failure:
            # The raw PTY tail only shows the composer. Report fixture progress
            # without dumping the provider's system prompt or request headers.
            ids = [m["tool_call_id"] for m in self.requests[-1]["messages"] if m["role"] == "tool"]
            raise AssertionError(
                f"{failure}\nFixture calls: {self.invocations()!r}, results: {ids!r}, "
                f"turn: {self.server.index}, screen: {[line.rstrip() for line in self.rows().values() if line.strip()]!r}"
            ) from None
        if "描述任务" not in view.split(label, 1)[-1]:
            self.expect("描述任务")
        results = network_results(self.requests[-1]["messages"])
        self.assertEqual([m["tool_call_id"] for m in results], [f"network-{number}"])
        self.assertIn(reason or f"RECORDED {url}", results[0]["content"])
        self.assertEqual(self.invocations(), before if reason else before + [url])

    def revoke(self, scope, host, notice):
        # Five modes, continue-after-reject and two grants exceed the seven
        # visible choices. Filter before clicking the scoped row.
        self.send("/permissions", "本会话已允许 1 项")
        row = f"撤销 · {scope}允许网站 · {host}"
        self.key(f"\x1b[200~{host}\x1b[201~", f"› {row}")
        self.point(row, notice)
        self.key("\x1b", "描述任务")

    def test_scopes_rejection_and_revocation(self):
        alpha, beta = "alpha.example.invalid", "beta.example.invalid"
        self.ask("首次询问", alpha)
        self.finish(1, scope="2 本会话允许")
        self.assertEqual(self.invocations(), [f"https://{alpha}/fixture"])

        self.finish(2, prompt="同站再次请求")
        self.assertEqual(len(self.invocations()), 2)
        self.ask("另一网站", beta)
        self.finish(3, reason="先不要访问")
        self.assertEqual(len(self.invocations()), 2)

        self.ask("重试另一网站", beta)
        self.finish(4, scope="3 这个项目一直允许")
        local = self.project / ".kiana" / "settings.local.json"
        rules = json.loads(local.read_text())["permissions"]["rules"]
        self.assertTrue(any(rule.get("domain") == beta for rule in rules))
        self.assertFalse(any(rule.get("domain") == alpha for rule in rules))
        self.finish(5, prompt="项目网站再次请求")
        self.assertEqual(self.invocations(), [f"https://{alpha}/fixture"] * 2 + [f"https://{beta}/fixture"] * 2)

        self.revoke("本项目", beta, f"已撤销本项目的网站放行：{beta}")
        rules = json.loads(local.read_text())["permissions"].get("rules", [])
        self.assertFalse(any(rule.get("domain") == beta for rule in rules))
        self.server.host = alpha
        self.finish(6, prompt="会话网站仍允许")
        self.ask("已撤销项目网站", beta)
        self.finish(7, reason="保持拒绝")
        self.revoke("本会话", alpha, "已撤销本会话授权")
        self.ask("已撤销会话网站", alpha)
        self.finish(8, reason="保持拒绝")
        self.assertEqual(len(self.invocations()), 5)
        self.quit()


if __name__ == "__main__":
    unittest.main()

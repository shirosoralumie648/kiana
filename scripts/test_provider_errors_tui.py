#!/usr/bin/env python3
"""Local transport errors and scoped approvals through the actual Agent terminal."""
import json
import shutil
import socket
import subprocess
import sys
import time
import unittest

import test_agent_tui as agent


def has_isolation():
    if sys.platform != "linux" or not shutil.which("bwrap"):
        return False
    return subprocess.run(["bwrap", "--ro-bind", "/", "/", "--unshare-net", "true"],
                          timeout=5, capture_output=True).returncode == 0


ISOLATION = has_isolation()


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
        if messages[-1]["role"] == "tool":
            self.chunk({"content": f"处理完毕{self.server.index}"}, "stop")
        else:
            self.server.index += 1
            if self.server.action == "curl":
                url = f"http://127.0.0.1:{self.server.server_port}/check{self.server.index}"
                self.tool("bash", {"command": f"curl -s --max-time 3 {url}"})
            elif self.server.action == "write":
                self.tool("write", {"path": "same.txt", "content": f"revision{self.server.index}"})
            elif self.server.action == "path":
                self.tool("bash", {"command": f"touch {self.server.target}"})
            else:
                self.tool("edit", dict(path="README.md", edits=[
                    dict(oldText="MISSING_ORIGINAL", newText="DO_NOT_SHOW_AS_APPLIED")]))
        self.wfile.write(b"data: [DONE]\n\n")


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
        # The final content delta precedes agent_end. Wait for the idle
        # composer before sending a new request, not a steering message.
        label = f"处理完毕{number}"
        view = self.key(key, label)
        if "描述任务" not in view.split(label, 1)[-1]:
            self.expect("描述任务")

    def test_session_file(self):
        self.server.action = "write"
        self.send("第一次", "本会话都允许")
        self.finished("\x1b[B\x1b[B\r", 1)
        self.send("第二次", "处理完毕2")
        self.assertEqual((self.project / "same.txt").read_text(), "revision2")
        self.send("/permissions", "本会话已允许 1 项")
        self.quit_after_dialog()

    def quit_after_dialog(self):
        self.key("\x1b", "Kiana Agent")
        self.quit()

    @unittest.skipUnless(ISOLATION and shutil.which("curl"),
                         "requires bubblewrap and curl")
    def test_network(self):
        self.server.action = "curl"
        self.send("一次", "仅允许这一次")
        self.key("\x1b[B\r", "在沙箱外重跑这一次")
        self.assertIn("不允许联网", self.output.decode(errors="replace"))
        self.assertEqual(self.server.urls, [])
        self.finished("\x1b[B\r", 1)
        self.assertEqual(self.server.urls, ["/check1"])
        self.send("二次", "仅允许这一次")
        self.key("\x1b[B\r", "本会话允许联网")
        self.finished("\x1b[B\x1b[B\r", 2)
        self.send("三次", "处理完毕3")
        self.assertEqual(self.server.urls, ["/check1", "/check2", "/check3"])
        self.send("/permissions", "含联网")
        self.quit_after_dialog()

    @unittest.skipUnless(ISOLATION, "requires bubblewrap")
    def test_write_path(self):
        self.server.action = "path"
        folder = self.root / "sibling"
        folder.mkdir()
        self.server.target = folder / "result"
        self.send("写入", "仅允许这一次")
        self.key("\x1b[B\r", "不允许写入目录")
        self.assertFalse(self.server.target.exists())
        self.finished("\x1b[B\r", 1)
        self.assertTrue(self.server.target.exists())
        self.quit()


if __name__ == "__main__":
    unittest.main()

"""Kill only our fixture Kiana worker and reopen the real UI against a local provider."""
from __future__ import annotations

import json
import re
import time
import unittest

from test_agent_tui import Model, Terminal


class CompletedCommandModel(Model):
    command_text = "printf 'one\\n' >> completed.txt"

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["content-length"])))
        self.server.requests.append(request)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        messages = request["messages"]
        last = str(messages[-1])
        try:
            if len(self.server.requests) == 2:
                # The first tool outcome is already in the transcript when this
                # second provider call starts. Leave that call unresolved.
                self.chunk({"content": "已收到第一次命令结果"})
                self.server.release.wait(timeout=20)
            elif messages[-1]["role"] == "tool" and "Verify the current result" in last:
                self.chunk({"content": "已核对，未重复运行"}, "stop")
            else:
                self.tool("bash", {"command": self.command_text})
            self.wfile.write(b"data: [DONE]\n\n")
        except (BrokenPipeError, ConnectionResetError):
            pass


class Interrupted(Terminal):
    args = ["--app", "agent", "--permission-mode", "default"]

    def reopen(self, *, expect=True):
        self.proc.kill()
        self.proc.wait(timeout=6)
        self.assertLess(self.proc.returncode, 0)
        self.args = [*Interrupted.args, "--continue"]
        count = len(self.requests)
        before = time.monotonic()
        self.launch_agent()
        if expect:
            if "上次在这里中断" not in self.view():
                self.expect("上次在这里中断", 5)
            elapsed = time.monotonic() - before
            print(f"reopen={elapsed:.3f}s", flush=True)
            self.assertLess(elapsed, 1.5)
        time.sleep(0.12)
        self.assertEqual(len(self.requests), count, "opening history must not call a model")

    def view(self):
        return re.sub(r"\x1b\[[?0-9;>]*[A-Za-z~]", "", self.output.decode(errors="replace"))

    def test_prompt_is_a_choice_and_dismissal_survives_reopening(self):
        self.send("SLOW_TURN", "正在等待第二段")
        self.reopen()
        self.assertIn("SLOW_TURN", self.view())
        self.assertIn("重新来", self.view())
        self.server.release.set()
        self.send("/recover discard", "已停止之前的任务")
        self.reopen(expect=False)
        self.assertNotIn("上次在这里中断", self.view())
        self.assertEqual(len(self.requests), 1)
        self.quit()

    def test_explicit_continue_can_still_request_approval(self):
        self.send("DELAY_WRITE", "正在核对写入")
        self.reopen()
        self.assertFalse((self.project / "delayed.txt").exists())
        self.server.release.set()
        self.send("/recover continue", "MUST_NOT_BE_WRITTEN")
        self.assertFalse((self.project / "delayed.txt").exists())
        self.approve("1", "已收到工具结果")
        self.assertEqual((self.project / "delayed.txt").read_text(), "MUST_NOT_BE_WRITTEN")
        self.assertEqual(len(self.requests), 3)
        self.quit()

    def test_pending_approval_never_becomes_permission(self):
        self.send("CHECK_WRITE", "APPROVAL_SENTINEL")
        self.reopen()
        self.assertIn("结果未知", self.view())
        self.assertFalse((self.project / "approval.txt").exists())
        self.send("/recover continue", "已收到工具结果")
        self.assertEqual(len(self.requests), 2)
        self.assertFalse((self.project / "approval.txt").exists())
        self.quit()

    def test_restart_only_edits_a_draft(self):
        self.send("SLOW_TURN", "正在等待第二段")
        self.reopen()
        self.send("/recover restart", "已取回原问题")
        self.assertIn("SLOW_TURN", self.view())
        self.assertEqual(len(self.requests), 1)
        self.key("\x03", "描述任务")
        self.quit()

    def test_completed_command_is_not_dispatched_again(self):
        self.server.RequestHandlerClass = CompletedCommandModel
        self.send("执行一次本地命令", "请求运行命令")
        self.approve("1", "已收到第一次命令结果")
        result = self.project / "completed.txt"
        self.assertEqual(result.read_text(), "one\n")
        self.reopen()
        self.assertIn("已有成功回执", self.view())
        self.server.release.set()
        self.send("/recover continue", "已核对，未重复运行")
        self.assertEqual(result.read_text(), "one\n")
        self.assertEqual(len(self.requests), 4)
        self.quit()

    def test_user_opt_in_waits_for_the_first_frame(self):
        self.send("SLOW_TURN", "正在等待第二段")
        settings = self.root / "agent" / "settings.json"
        config = json.loads(settings.read_text())
        config.setdefault("ui", {})["resumeInterrupted"] = True
        settings.write_text(json.dumps(config))
        self.reopen()
        self.server.release.set()
        self.expect("第二段到达", 8)
        self.assertEqual(len(self.requests), 2)
        self.quit()


if __name__ == "__main__":
    unittest.main()

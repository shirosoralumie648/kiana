#!/usr/bin/env python3
"""Agent block navigation against a local streaming model and an 80-column PTY."""
import base64
import json
import threading
import unittest

import test_agent_tui as agent
import test_terminal_mouse as mouse


class BlocksModel(agent.Model):
    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["content-length"])))
        self.server.requests.append(request)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        messages = request["messages"]
        query = json.dumps([m for m in messages if m["role"] == "user"])
        tools = [m for m in messages if m["role"] == "tool"]
        if "BLOCK_LIVE" in query and not tools:
            self.tool("bash", dict(command="for i in 1 2 3 4 5 6; do echo STREAM-$i; sleep 1; done"))
        elif "BLOCK_TOOLS" in query and not tools:
            calls = []
            for i in range(3):
                args = json.dumps({"path": f"file{i}.txt"})
                calls.append(dict(index=i, id=f"read-{i}", type="function",
                                  function=dict(name="read", arguments=args)))
            self.chunk({"tool_calls": calls}, "tool_calls")
        else:
            if "BLOCK_THOUGHT" in query:
                self.chunk({"reasoning_content": "开头的可见内容\n最后一行"})
                self.server.release.wait(timeout=10)
            elif "BLOCK_SCROLL" in query:
                self.chunk({"content": "\n".join(f"LINE{i:02d}" for i in range(55)) + "\n"})
                self.server.release.wait(timeout=10)
            self.chunk({"content": "回复已完成"}, "stop")
        self.wfile.write(b"data: [DONE]\n\n")


class BlocksTerminal(agent.Terminal):
    env_changes = {"SSH_TTY": "/dev/pts/fixture", "DISPLAY": "", "WAYLAND_DISPLAY": ""}
    width = 80
    height = 28
    display = None

    def completed_thought(self, view):
        # The first text delta can be painted before the reasoning end event.
        if "思考了" not in view:
            view = self.expect("思考了")
        self.assertIn("回复已完成", view)
        return view

    def launch_agent(self):
        self.server.RequestHandlerClass = BlocksModel
        self.server.release = threading.Event()
        self.addCleanup(self.server.release.set)
        for i in range(3):
            (self.project / f"file{i}.txt").write_text(f"CONTENT_{i}\n")
        if self.display is not None:
            path = self.root / "agent" / "settings.json"
            settings = json.loads(path.read_text())
            settings["ui"] = {"thinking": self.display}
            path.write_text(json.dumps(settings))
        super().launch_agent()


class RuleModel(agent.Model):
    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["content-length"])))
        self.server.requests.append(request)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        if request["messages"][-1]["role"] == "tool":
            self.chunk({"content": f"完成第{len(self.server.requests) // 2}次请求"}, "stop")
        else:
            self.chunk({"content": "先核对参数再运行"})
            self.tool("bash", {"command": self.server.command})
        self.wfile.write(b"data: [DONE]\n\n")


class ApprovalTerminal(mouse.Mouse):
    def assert_stopped_at_first_step(self, view, command):
        # PTY paints can include older denials. Check the last command before the stop.
        turn, stopped, _ = view.rpartition("本轮已停止")
        self.assertTrue(stopped, view)
        _, shown, result = turn.rpartition(f"运行 {command}")
        self.assertTrue(shown, turn)
        self.assertRegex(result, r"^\s+已拒绝\s+│ 已拒绝，本轮停在第 1 步。可以直接告诉它换个做法。\s+·\s+$")
        self.assertNotIn("This turn has stopped at step", view)


class SessionGrants(ApprovalTerminal):
    args = ["--app", "agent", "--permission-mode", "default"]
    width = 90
    height = 24

    def launch_agent(self):
        self.server.RequestHandlerClass = RuleModel
        self.server.command = "cargo test --help"
        super().launch_agent()

    def test_prefix_is_editable_session_scoped_and_revocable(self):
        view = self.send("本地验证", "本会话允许同类命令")
        self.assertIn("先核对参数再运行", view)
        self.assertIn("以「cargo test」为前缀", view)
        self.key("e", "保存前缀")
        self.key("\x15cargo\r", "须保留程序")
        self.key("\x15cargo test\r", "本会话允许同类命令")
        self.approve("2", "完成第1次请求")
        self.server.command = "cargo test -p kiana-tui --help"
        self.send("第二次", "完成第2次请求")
        self.server.command = "cargo publish --help"
        self.send("不同子命令", "请求运行命令")
        self.key("4", "填写拒绝理由")  # 联网命令的卡多一项“本项目”。
        self.key("只需要测试\r", "完成第3次请求")
        self.assertIn("只需要测试", str(self.requests[-1]["messages"][-1]))
        self.send("/permissions", "命令前缀 · cargo test")
        self.point("命令前缀 · cargo test", "已撤销本会话授权")
        self.key("\x1b", "描述任务")
        self.server.command = "cargo test --help"
        self.send("再次测试", "请求运行命令")
        view = self.key("\x1b", "本轮已停止")
        self.assert_stopped_at_first_step(view, self.server.command)
        if "描述任务" not in view:
            self.expect("描述任务")
        self.assertEqual(len(self.requests), 7)
        self.quit()

    def test_dangerous_command_defaults_to_reject_without_prefix(self):
        self.server.command = "rm --help"
        view = self.send("检查", "高风险")
        self.assertNotIn("本会话允许同类命令", view)
        view = self.confirm("本轮已停止")
        self.assert_stopped_at_first_step(view, self.server.command)
        if "描述任务" not in view:
            self.expect("描述任务")
        self.assertEqual(len(self.requests), 1)
        self.quit()



class ApprovalHistoryModel(agent.Model):
    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["content-length"])))
        self.server.requests.append(request)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        n = sum(m["role"] == "tool" for m in request["messages"])
        if n == 0:
            self.chunk({"content": "先检查现场，再运行测试"})
            self.tool("read", dict(path="main.py"))
        elif n == 1:
            self.tool("edit", dict(path="main.py", edits=[
                dict(oldText="print(17)", newText="print(19)")
            ]))
        elif n == 2:
            self.tool("bash", {"command": "for i in 1 2 3 4 5 6; do echo line $i; sleep 1; done"})
        else:
            self.chunk({"content": "已收到决定"}, "stop")
        self.wfile.write(b"data: [DONE]\n\n")


class ApprovalHistory(ApprovalTerminal):
    args = ["--app", "agent", "--permission-mode", "default"]
    width = 88
    height = 36

    def launch_agent(self):
        self.server.RequestHandlerClass = ApprovalHistoryModel
        (self.project / "main.py").write_text("print(17)")
        super().launch_agent()

    def test_execution_card_shows_prior_edit_and_exact_scope(self):
        self.send("fix main.py", "仅允许这一次")
        self.approve("1", "请求运行命令")
        view = "\n".join(self.rows().values())
        self.assertIn("先检查现场，再运行测试", view)
        self.assertIn("print(17)", view)
        self.assertIn("print(19)", view)
        self.assertIn("本会话允许这条命令", view)
        self.assertNotIn("高风险", view)
        self.assertNotIn("命令可能有危险", view)
        view = self.key("\x1b", "本轮已停止")
        self.assert_stopped_at_first_step(view, "for i in 1 2 3 4 5 6; do echo line $i; sleep 1; done")
        if "描述任务" not in view:
            self.expect("描述任务")
        self.assertEqual(len(self.requests), 3)
        self.quit()


class StreamingTool(BlocksTerminal):
    args = ["--app", "agent", "--permission-mode", "default"]

    def test_last_lines_paint_before_the_command_finishes(self):
        view = self.send("BLOCK_LIVE", "请求运行命令")
        self.assertNotIn("高风险", view)
        self.assertIn("本会话允许这条命令", view)
        self.approve("1", "STREAM-1")
        for i in range(2, 7):
            live = self.expect(f"STREAM-{i}", 3)
            self.assertIn("进行中", live)
            self.assertNotIn("回复已完成", live)
        self.expect("回复已完成")
        done = "\n".join(mouse.Mouse.rows(self).values())
        for text in ["退出码 0", "STREAM-4", "STREAM-5", "STREAM-6"]:
            self.assertIn(text, done)
        self.assertNotIn("STREAM-3", done)
        self.quit()


class Blocks(BlocksTerminal):
    def test_live_then_folded_thinking_and_keyboard_expansion(self):
        live = self.send("BLOCK_THOUGHT", "最后一行")
        self.assertIn("思考中", live)
        self.assertNotIn("开头的可见内容", live)
        self.server.release.set()
        done = self.completed_thought(self.expect("回复已完成"))
        self.assertIn("思考了", done)
        self.assertNotIn("开头的可见内容", done)
        self.key("\x1b[1;5A", "复制")
        self.key("\x1b[1;5A", "思考了")
        self.key("\r", "开头的可见内容")
        self.key("继续输入", "继续输入")
        self.assertEqual(len(self.requests), 1)
        self.key("\x03", "描述任务")
        self.quit()

    def test_group_then_expand_middle_tool_without_mouse(self):
        done = self.send("BLOCK_TOOLS", "回复已完成")
        self.assertIn("等 3 个文件", done)
        self.assertNotIn("CONTENT_1", done)
        self.key("\x1b[1;5A", "复制")
        self.key("\x1b[1;5A", "等 3 个文件")
        self.key("\r", "file1.txt")
        self.key("\x1b[1;5B", "file0.txt")
        self.key("\x1b[1;5B", "file1.txt")
        expanded = self.key("\r", "CONTENT_1")
        self.assertNotIn("CONTENT_0", expanded)
        self.assertNotIn("CONTENT_2", expanded)
        self.key("\x1b", "描述任务")
        self.quit()

    def test_ssh_copy_sends_only_selected_block(self):
        self.server.release.set()
        self.completed_thought(self.send("BLOCK_THOUGHT", "回复已完成"))
        self.key("\x1b[1;5A", "复制")
        self.key("\x1b[1;5A", "思考了")
        self.key("c", "已复制当前内容")
        payload = base64.b64encode("开头的可见内容\n最后一行".encode())
        self.assertIn(b"\x1b]52;c;" + payload + b"\x07", self.output)
        # End leaves transcript focus with a complete escape sequence, so
        # the following Ctrl+D cannot be combined with a standalone Escape.
        self.key("\x1b[F", "描述任务")
        self.quit()

    def test_scroll_is_anchored_until_end(self):
        self.send("BLOCK_SCROLL", "LINE54")
        before = self.key("\x1b[5~", "回到最新")
        self.server.release.set()
        after = self.expect("有新内容")
        self.assertNotIn("回复已完成", after)
        self.assertTrue(any(f"LINE{i:02d}" in before and f"LINE{i:02d}" in after for i in range(55)))
        self.key("\x1b[F", "回复已完成")
        self.quit()


class Hidden(BlocksTerminal):
    display = "hidden"

    def test_live_then_folded_thinking_and_keyboard_expansion(self):
        self.server.release.set()
        self.send("BLOCK_THOUGHT", "回复已完成")
        for word in ["思考了", "最后一行", "开头的可见内容"]:
            self.assertNotIn(word.encode(), self.output)
        self.quit()


class Expanded(BlocksTerminal):
    display = "expanded"

    def test_live_then_folded_thinking_and_keyboard_expansion(self):
        self.server.release.set()
        done = self.completed_thought(self.send("BLOCK_THOUGHT", "回复已完成"))
        self.assertIn("思考了", done)
        self.assertIn("开头的可见内容", done)
        self.quit()


if __name__ == "__main__":
    unittest.main()

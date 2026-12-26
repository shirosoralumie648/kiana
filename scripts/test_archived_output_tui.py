#!/usr/bin/env python3
"""Exercise tool-output archival through a real Agent PTY and loopback SSE model."""
import json
import re
import threading
import unittest

import test_agent_tui as agent

ROW = re.compile(r"ARCHIVE_ROW_(\d{4})")
REFERENCE = re.compile(r"artifact://[A-Za-z0-9._-]+")


class ArchiveModel(agent.Model):
    """Emit a shell call, then read the handle actually returned by the agent."""

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["content-length"])))
        self.server.requests.append(request)
        tools = [m for m in request["messages"] if m.get("role") == "tool"]
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        try:
            if not tools:
                self.call("archive-shell", "bash", {"command": "cat archive-input.txt"})
            elif self.server.high_limit:
                self.chunk({"content": "HIGH_LIMIT_COMPLETE"}, "stop")
            elif len(tools) == 1:
                self.server.first_result = tools[0]
                match = REFERENCE.search(json.dumps(tools[0], ensure_ascii=False))
                self.server.archive_ready.set()
                self.server.continue_read.wait(timeout=180)
                if match:
                    self.call("archive-read", "read", {
                        "path": match.group(), "offset": 1998, "limit": 5,
                    })
                else:
                    # Finish instead of hanging; the test reports the missing handle.
                    self.chunk({"content": "ARCHIVE_HANDLE_MISSING"}, "stop")
            else:
                self.chunk({"content": "ARCHIVE_READ_COMPLETE"}, "stop")
            self.wfile.write(b"data: [DONE]\n\n")
            self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError):
            pass

    def call(self, call_id, name, args):
        self.chunk({"tool_calls": [{
            "index": 0, "id": call_id, "type": "function",
            "function": {"name": name, "arguments": json.dumps(args, ensure_ascii=False)},
        }]}, "tool_calls")


class ArchiveTerminal(agent.Terminal):
    # Keep this test independent of approval prompts; all files are disposable.
    args = ["--app", "agent", "--permission-mode", "bypass"]
    limit = 8000
    height = 180
    width = 100

    def launch_agent(self):
        # Terminal.start has created both project and profile at this point.
        self.source_lines = [f"ARCHIVE_ROW_{i:04d} 示例数据" for i in range(1, 3001)]
        (self.project / "archive-input.txt").write_text("\n".join(self.source_lines) + "\n")
        settings_path = self.root / "agent" / "settings.json"
        settings = json.loads(settings_path.read_text())
        settings.setdefault("tools", {})["outputTokenLimit"] = self.limit
        if self.limit > 8000:
            # Avoid the separate legacy 30k-character spill masking this check.
            settings.setdefault("shell", {})["maxOutputChars"] = 100_000
        settings_path.write_text(json.dumps(settings))
        super().launch_agent()

    def start(self):
        super().start()
        self.server.RequestHandlerClass = ArchiveModel
        self.server.high_limit = self.limit > 8000
        self.server.archive_ready = threading.Event()
        self.server.continue_read = threading.Event()
        self.addCleanup(self.server.continue_read.set)
        self.server.first_result = None

    def show_middle_of_expanded_tool(self):
        # A tall viewport needs far fewer pages, while each paint remains a real
        # PTY frame. Scan page by page so exact wrapping and scroll size can vary.
        self.key("\x0f", "已展开")
        for _ in range(30):
            self.press("\x1b[5~")
            view = self.expect("ARCHIVE_ROW_", timeout=5)
            if "ARCHIVE_ROW_2000" in view:
                return
        self.fail("Expanded archived output did not show line 2000 while paging")

    @staticmethod
    def tool_text(message):
        content = message.get("content", "")
        return content if isinstance(content, str) else json.dumps(content, ensure_ascii=False)

    def test_archived_result_can_be_read_and_history_is_append_only(self):
        try:
            self.send("请读取归档测试文件", "完整输出已存档")
            self.assertTrue(self.server.archive_ready.wait(10))
            second_request = self.requests[1]
            tool = self.server.first_result
            text = self.tool_text(tool)
            handle = REFERENCE.search(text)
            self.assertIsNotNone(handle, text[-1000:])
            rows = [int(n) for n in ROW.findall(text)]
            # #414: the preview fills the 8000-token budget from both ends.
            # Each row is 8.5 tokens, the archived label is 36 tokens, so the
            # 7960-token room splits into 468 head and 468 tail rows.
            self.assertEqual(rows, list(range(1, 469)) + list(range(2533, 3001)))
            self.assertNotIn("ARCHIVE_ROW_2000", text)
            self.show_middle_of_expanded_tool()
            # Paging preserves the reading position as new content arrives.
            self.press("\x1b[F")
        finally:
            self.server.continue_read.set()
        self.expect("ARCHIVE_READ_COMPLETE", timeout=45)
        self.assertGreaterEqual(len(self.requests), 3)
        third_request = self.requests[2]
        first_messages = self.requests[0]["messages"]
        second_messages = second_request["messages"]
        third_messages = third_request["messages"]
        self.assertEqual(second_messages[:len(first_messages)], first_messages)
        self.assertEqual(third_messages[:len(second_messages)], second_messages)
        read_result = [m for m in third_messages if m.get("role") == "tool"][-1]
        self.assertIn("ARCHIVE_ROW_2000", self.tool_text(read_result))
        self.assertIn(handle.group(), json.dumps(third_messages, ensure_ascii=False))
        self.quit()


class ArchiveHighLimit(ArchiveTerminal):
    limit = 1_000_000

    # Avoid inheriting the low-limit test under a different configuration.
    test_archived_result_can_be_read_and_history_is_append_only = None

    def test_high_limit_keeps_existing_tool_result_behavior(self):
        self.send("请读取不归档测试文件", "HIGH_LIMIT_COMPLETE")
        self.assertGreaterEqual(len(self.requests), 2)
        tools = [m for m in self.requests[1]["messages"] if m.get("role") == "tool"]
        self.assertEqual(len(tools), 1)
        result = self.tool_text(tools[0])
        # The pre-existing shell line/byte limit may still truncate, but the new
        # history budget must not introduce an archive reference at this limit.
        self.assertNotRegex(result, REFERENCE)
        self.assertIn("ARCHIVE_ROW_3000", result)
        self.assertNotIn("完整输出已存档", result)
        before = self.requests[0]["messages"]
        self.assertEqual(self.requests[1]["messages"][:len(before)], before)
        self.quit()


if __name__ == "__main__":
    unittest.main()

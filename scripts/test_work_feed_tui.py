#!/usr/bin/env python3
"""Work's real PTY must show failed tool calls even if the model claims success."""
import json
import threading
import time
import unittest

import test_agent_tui as agent
import test_work_team_tui as work


class MissingTools(agent.Model):
    """Loopback-only model: issue three unknown tools, then claim success."""
    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["content-length"])))
        self.server.requests.append(request)
        names = ("read", "edit", "bash")
        step = self.server.feed_step
        self.server.feed_step += 1
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        try:
            if step < len(names):
                name = names[step]
                arguments = {"read": {"path": "main.py"},
                             "edit": {"path": "main.py", "oldText": "old", "newText": "new"},
                             "bash": {"command": "echo NEVER_RUN"}}[name]
                self.chunk({"tool_calls": [{"index": 0, "id": f"unknown-{step}", "type": "function",
                                           "function": {"name": name, "arguments": json.dumps(arguments)}}]},
                           "tool_calls")
            else:
                self.chunk({"content": "CLAIMED_SUCCESS 已经改好了"}, "stop")
            self.wfile.write(b"data: [DONE]\n\n")
            self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError):
            pass


class WorkFeed(unittest.TestCase):
    setUp = work.Desk.setUp
    size = work.Desk.size
    press = work.Desk.press
    terminate = work.Desk.terminate
    expect = work.Desk.expect
    key = work.Desk.key
    quit = work.Desk.quit

    def start(self):
        self.server.RequestHandlerClass = MissingTools
        self.server.feed_step = 0
        work.Desk.start(self)

    def test_unknown_tool_failures_visible_despite_success_claim(self):
        preview = self.key("\x1b[200~请修改 main.py 并验证\x1b[201~\r", "CLAIMED_SUCCESS")
        self.assertGreaterEqual(self.server.feed_step, 4, "model did not complete the three-call sequence")
        self.assertGreaterEqual(len(self.requests), 4)
        # Prove that each failed tool result actually reached the next model call.
        seen = json.dumps(self.requests[-1]["messages"], ensure_ascii=False)
        for name in ("read", "edit", "bash"):
            self.assertIn(f"Tool '{name}' not found", seen)
            self.assertIn(f"Tool '{name}' not found", preview)
        # Repaint the current screen after expanding tool output; do not accept
        # a tool name merely because it appeared in an earlier frame.
        view = self.key("\x0f", "CLAIMED_SUCCESS")
        for name in ("read", "edit", "bash"):
            self.assertIn(name, view)
            self.assertIn(f"Tool '{name}' not found", view)
        self.assertFalse((self.root / "main.py").exists())
        self.quit()


class SlowWork(agent.Model):
    """Hold the first response until the test has exercised in-flight keys."""
    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["content-length"])))
        self.server.requests.append(request)
        first = len(self.server.requests) == 1
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        try:
            if first:
                self.chunk({"content": "WAITING_FIRST"})
                self.server.release.wait(timeout=20)
            self.chunk({"content": "FIRST_FINISHED" if first else "LATER_FINISHED"}, "stop")
            self.wfile.write(b"data: [DONE]\n\n")
            self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError):
            pass


def last_user_text(request):
    messages = [m for m in request["messages"] if m.get("role") == "user"]
    if not messages:
        return ""
    content = messages[-1].get("content", "")
    if isinstance(content, str):
        return content
    return "".join(part.get("text", "") for part in content if isinstance(part, dict))


class WorkControls(unittest.TestCase):
    setUp = work.Desk.setUp
    size = work.Desk.size
    press = work.Desk.press
    terminate = work.Desk.terminate
    expect = work.Desk.expect
    key = work.Desk.key
    quit = work.Desk.quit

    def start(self):
        self.server.RequestHandlerClass = SlowWork
        self.server.release = threading.Event()
        self.addCleanup(self.server.release.set)
        work.Desk.start(self)

    def start_held_turn(self):
        self.key("START_TURN\r", "WAITING_FIRST")
        self.assertEqual(len(self.requests), 1)

    def wait_for_request(self, text):
        def found():
            return any(text in last_user_text(request) for request in self.requests)
        work.drain_pty(self.master, found, time.monotonic() + 12)
        self.assertTrue(found(), f"missing model request for {text!r}")

    def test_enter_steers_current_turn_and_tab_queues_next(self):
        self.start_held_turn()
        self.key("STEER_CURRENT\r", "已追加到本轮")
        self.key("QUEUE_NEXT\t", "排队中")
        self.assertEqual(len(self.requests), 1, "queued message started while first turn was held")
        self.server.release.set()
        self.wait_for_request("QUEUE_NEXT")
        users = [last_user_text(request) for request in self.requests]
        steer = next((i for i, text in enumerate(users) if "STEER_CURRENT" in text), None)
        queued = next((i for i, text in enumerate(users) if "QUEUE_NEXT" in text), None)
        self.assertIsNotNone(steer, "steering never reached the model")
        self.assertIsNotNone(queued, "queued turn never reached the model")
        self.assertLess(steer, queued, "steering and the queued turn were not distinct and ordered")
        self.quit()

    def test_escape_stops_inflight_turn_and_allows_next(self):
        self.start_held_turn()
        self.key("\x1b", "正在停止")
        self.server.release.set()
        # Let cancellation settle while continuously draining the PTY.
        work.drain_pty(self.master, lambda: False, time.monotonic() + 1)
        self.key("AFTER_STOP\r", "LATER_FINISHED")
        self.wait_for_request("AFTER_STOP")
        self.quit()

    def test_ctrl_c_clears_draft_during_reply_then_double_ctrl_c_exits(self):
        self.start_held_turn()
        self.key("UNSENT_DRAFT", "UNSENT_DRAFT")
        view = self.key("\x03", "WAITING_FIRST")
        self.assertNotIn("UNSENT_DRAFT", view)
        self.assertNotIn("再按一次 Ctrl+C", view)
        self.assertIsNone(self.proc.poll())
        self.server.release.set()
        self.expect("FIRST_FINISHED")
        self.assertEqual(len(self.requests), 1)
        self.key("\x03", "再按一次 Ctrl+C 退出")
        self.quit("\x03")

    def test_exit_confirmation_survives_background_completion(self):
        self.start_held_turn()
        self.key("\x03", "再按一次 Ctrl+C 退出")
        self.server.release.set()
        idle = self.expect("Enter 发送")
        # The last frame after the reply is committed must still tell the
        # user what the second keypress will do.
        self.assertIn("FIRST_FINISHED", idle)
        self.assertIn("再按一次 Ctrl+C 退出", idle.rsplit("FIRST_FINISHED", 1)[-1])
        self.quit("\x03")

    def test_shift_tab_changes_permission_not_section(self):
        first = self.key("\x1b[Z", "已切到改文件不问")
        self.assertIn("私人管家", first)
        second = self.key("\x1b[Z", "已切到只读")
        self.assertIn("私人管家", second)
        self.assertFalse(self.requests)
        self.quit()


if __name__ == "__main__":
    unittest.main()

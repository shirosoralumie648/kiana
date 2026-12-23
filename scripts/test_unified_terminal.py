#!/usr/bin/env python3
"""Exercise both live controllers on one keyboard and one physical PTY."""
import json
import os
import pty
import select
import shutil
import subprocess
import sys
import threading
import time
import unittest
from pathlib import Path

import test_agent_tui as agent
import test_terminal_mouse as mouse

SWITCH = "\x1b[9;5u"
ESC = "\x1b"


@unittest.skipUnless(shutil.which("cargo"), "requires a Rust workspace")
class WorkspaceLaunch(unittest.TestCase):
    def test_plain_cargo_run_selects_the_unified_cli(self):
        # The virtual workspace has several binaries. A second default-run
        # would make the root command ambiguous, even in a different crate.
        repository = Path(__file__).resolve().parents[1]
        metadata = json.loads(subprocess.check_output(
            ["cargo", "metadata", "--locked", "--offline", "--no-deps", "--format-version", "1"],
            cwd=repository, timeout=30,
        ))
        defaults = [
            (package["name"], package["default_run"])
            for package in metadata["packages"]
            if package["id"] in metadata["workspace_default_members"] and package.get("default_run")
        ]
        self.assertEqual(defaults, [("kiana-coding-agent", "kiana")])


class Streams(agent.Model):
    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["content-length"])))
        self.server.requests.append(request)
        text = json.dumps([m for m in request["messages"] if m.get("role") == "user"], ensure_ascii=False)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        try:
            if "LONG_AGENT" in text and "NEW_TURN" not in text:
                self.chunk({"content": "AGENT_FIRST · "})
                self.server.release.wait(timeout=40)
                self.chunk({"content": "AGENT_LAST"}, "stop")
            elif "PM_ONLY" in text:
                self.chunk({"content": "PM_REPLY_COMPLETE"}, "stop")
            else:
                self.chunk({"content": "AGENT_NEW_COMPLETE"}, "stop")
            self.wfile.write(b"data: [DONE]\n\n")
            self.server.finished.set()
        except (ConnectionResetError, BrokenPipeError):
            pass


class Shell(mouse.Mouse):
    width = 114
    height = 32

    def launch_agent(self):
        self.server.finished = threading.Event()
        self.server.RequestHandlerClass = Streams
        super().launch_agent()


class NoSelection(Shell):
    configured = False

    def test_no_model_placeholder_in_either_tab(self):
        for tab in ["Kiana Agent", "Kiana Work", "Kiana Agent"]:
            if tab not in "".join(self.rows().values()):
                self.key(SWITCH, tab)
            frame = "".join(self.rows().values())
            self.assertIn("未选择模型 · /model", frame)
            self.assertNotIn("unknown · off", frame)
            self.assertNotIn("另一个标签选择", frame)
        self.assertFalse(self.requests)
        self.quit()


class StartAgent(Shell):
    args = []

    def test_local_skills_open_in_the_default_work_tab(self):
        self.key(SWITCH, "Kiana Work")
        self.send("/work skills", "项目技能")
        self.key("\x1b", "和管家聊聊")
        self.key(SWITCH, "Kiana Agent")
        self.assertFalse(self.requests)
        self.quit()

    def test_simultaneous_conversations_keep_outputs_and_contexts_separate(self):
        self.send("LONG_AGENT", "AGENT_FIRST")
        self.key(SWITCH, "Kiana Work")
        self.send("PM_ONLY", "PM_REPLY_COMPLETE")
        self.assertNotIn("LONG_AGENT", json.dumps(self.requests[-1]))
        self.server.release.set()
        self.key(SWITCH, "Kiana Agent")
        if "AGENT_LAST" not in "".join(self.rows().values()):
            self.expect("AGENT_LAST")
        view = "".join(self.rows().values())
        self.assertIn("AGENT_FIRST", view)
        self.assertNotIn("PM_REPLY_COMPLETE", view)
        self.send("NEW_TURN", "AGENT_NEW_COMPLETE")
        self.assertNotIn("PM_ONLY", json.dumps(self.requests[-1]))
        self.assertEqual(len(self.requests), 3)
        self.quit()

    def test_switch_keys_support_legacy_and_extended_terminals(self):
        self.key("keep draft", "keep draft")
        self.key("\x1b[24~", "Kiana Work")
        self.key("\x1b[27;5;9~", "keep draft")
        self.key("\x1e", "Kiana Work")
        self.key(SWITCH, "keep draft")
        self.key("\x15", "描述任务")
        self.assertFalse(self.requests)
        self.quit()

    def test_reopen_work_after_another_window_releases_the_desk(self):
        master, slave = pty.openpty()
        self.addCleanup(os.close, master)
        with subprocess.Popen(self.cli, cwd=self.project, env=self.env,
                              stdin=slave, stdout=slave, stderr=slave,
                              start_new_session=True) as other:
            os.close(slave)
            try:
                # Wait for a painted desk, not a fixed startup delay.
                deadline = time.monotonic() + 15
                data = b""
                while "私人管家".encode() not in data and time.monotonic() < deadline:
                    if select.select([master], [], [], 0.2)[0]:
                        data += os.read(master, 65536)
                self.assertIn("私人管家".encode(), data)
                self.key("original draft", "original draft")
                self.key(SWITCH, "无法打开另一标签")
                self.assertIn("original draft", "".join(self.rows().values()))
            finally:
                other.terminate()
        self.key(SWITCH, "Kiana Work")
        self.point("Agent", "original draft")
        self.key("\x15", "描述任务")
        self.assertFalse(self.requests)
        self.quit()

    def test_peer_commands_require_fresh_confirmation(self):
        self.send("/pmp", "这是 Work 的命令")
        self.key(ESC, "描述任务")
        self.send("/progress", "按 Enter 切到 Work")
        self.key("\r", "进行中")
        self.send("/diff", "这是 Agent 的命令")
        self.key("\r", "Git 改动")
        self.key(ESC, "Kiana Agent")
        self.assertFalse(self.requests)
        self.quit()

    def test_two_drafts_and_keyboard_only_sections(self):
        self.key("project note", "project note")
        self.key("\x1e", "Kiana Work")
        self.key("private note", "private note")
        self.key("\x18", "进行中")
        self.key("\x18", "产品研发组")
        self.key("\x18", "private note")
        self.key("\x10", "/pmp")
        self.key(ESC, "private note")
        self.key(SWITCH, "project note")
        self.key("\x10", "选择对话模型")
        self.key("pmp", "/pmp")
        self.key(ESC, "project note")
        self.key("\x15", "描述任务")
        self.assertFalse(self.requests)
        self.quit()

    def test_shared_preferences_and_return(self):
        self.send("/work", "Kiana Work")
        self.send("/model", "local-second")
        self.point("local-second", "Enter 确认切换")
        self.assertFalse(self.requests)
        self.point("确认切换", "已切换至")
        self.send("/agent", "Kiana Agent")
        self.send("NEW_TURN", "AGENT_NEW_COMPLETE")
        self.assertEqual(self.requests[-1]["model"], "local-second")
        if "Enter 发送" not in "".join(self.rows().values()):
            self.expect("Enter 发送")
        self.send("/model fixture/local-test", "Enter 确认切换")
        self.key("\r", "已切换至")
        self.send("/work", "Kiana Work")
        self.send("PM_ONLY", "PM_REPLY_COMPLETE")
        self.assertEqual(self.requests[-1]["model"], "local-test")
        self.quit()

    def test_dispatch_commands_and_tab_clicks_are_local(self):
        self.send("/teams", "这是 Work 的命令")
        self.key("\r", "产品研发组")
        self.point("Agent", "Kiana Agent")
        self.point("Work", "产品研发组")
        self.key("\x1bOP", "私人管家")
        self.send(":work portfolio", "项目")
        self.assertFalse(self.requests)
        self.quit()


class FocusedPersonal(Shell):
    args = []

    def start(self):
        result = subprocess.run([*self.cli, "-p", "/work create 保留这项事务"],
                                cwd=self.root, env=self.env,
                                input="", text=True, capture_output=True, timeout=20)
        self.assertEqual(result.returncode, 0, result.stderr)
        super().start()

    def test_focused_pm_can_switch_and_return_home_without_losing_either_draft(self):
        self.key("original draft", "original draft")
        self.key(SWITCH, "Kiana Work")
        self.send("/work list", "保留这项事务")
        self.key("focused draft", "focused draft")
        self.key(SWITCH, "original draft")
        self.key("\x1b[24~", "focused draft")
        self.key("\x15", "Kiana Work")
        self.send("/agent", "original draft")
        self.key("\x15", "描述任务")
        self.send("/work home", "和管家聊聊")
        self.key(SWITCH, "Kiana Agent")
        self.assertFalse(self.requests)
        self.quit()


class StartWork(Shell):
    args = ["work"]

    def test_work_first_uses_invoking_checkout_for_agent_only(self):
        self.send("/agent", "Kiana Agent")
        self.send("/status", "~/kiana-project")
        self.send("/work", "Kiana Work")
        self.send("/permissions", "只读")
        self.key(ESC, "私人管家")
        self.assertFalse(self.requests)
        self.quit()



@unittest.skipUnless(sys.platform.startswith(("linux", "darwin")), "Unix PTY server")
class Reattach(Shell):
    args = ["terminal", "--name", "test"]
    target = "Kiana Agent"

    def start(self):
        self.sock = self.root / "agent" / "terminals" / "test.sock"
        self.addCleanup(self.stop_server)
        super().start()

    def stop_server(self):
        # Keep a failed assertion from leaving the isolated session running.
        if not self.sock.exists():
            return
        self.server.release.set()
        self.target = "Ctrl+Tab"
        try:
            self.launch_agent()
            self.press("\x03\x03\x03")
            self.proc.wait(timeout=4)
        finally:
            self.terminate()

    def expect_startup(self):
        self.expect(self.target)

    def reconnect(self, target):
        self.target = target
        self.args = ["terminal", "--attach", "--name", "test"]
        self.launch_agent()

    def closed(self):
        self.quit()
        until = time.monotonic() + 3
        while self.sock.exists() and time.monotonic() < until:
            time.sleep(0.05)
        self.assertFalse(self.sock.exists())

    def test_disconnect_keeps_task_active_tab_and_draft(self):
        self.assertEqual(self.sock.stat().st_mode & 0o777, 0o600)
        self.assertEqual(self.sock.parent.stat().st_mode & 0o777, 0o700)
        self.send("LONG_AGENT", "AGENT_FIRST")
        self.key(SWITCH, "Kiana Work")
        self.key("pm draft", "pm draft")
        self.proc.kill()
        self.proc.wait(timeout=5)
        self.server.release.set()
        # Complete the server response while no client is attached.
        self.assertTrue(self.server.finished.wait(5))
        self.reconnect("pm draft")
        self.assertIn("私人管家", "".join(self.rows().values()))
        self.key(SWITCH, "AGENT_LAST")
        self.assertIn("AGENT_FIRST", "".join(self.rows().values()))
        self.assertEqual(len(self.requests), 1)
        self.closed()

    def test_reject_second_writer_detach_resize_and_close(self):
        other, terminal = pty.openpty()
        self.addCleanup(os.close, other)
        try:
            writer = subprocess.run([*self.cli[:2], *self.args, "--attach"], env=self.env,
                                    cwd=self.project, stdin=terminal, stdout=terminal,
                                    stderr=subprocess.PIPE, timeout=4, check=False)
        finally:
            os.close(terminal)
        self.assertNotEqual(writer.returncode, 0)
        self.assertIn("另一客户端", writer.stderr.decode())
        self.key("draft", "draft")
        agent.Terminal.quit(self, "\x1d")
        self.assertTrue(self.sock.is_socket())
        self.width, self.height = 88, 24
        self.reconnect("draft")
        self.key("\x03", "描述任务")
        self.assertEqual(max(self.rows()), 24)
        self.assertFalse(self.requests)
        self.closed()

    def test_refuse_bad_names_and_shared_directory(self):
        for args, msg in [
            (["--name", "../tmp"], "终端名称"),
            (["--name", "main"], "独占"),
        ]:
            self.sock.parent.chmod(0o750)
            try:
                result = subprocess.run([*self.cli[:2], "terminal", *args], env=self.env,
                                        cwd=self.project, capture_output=True, timeout=3, check=False)
            finally:
                self.sock.parent.chmod(0o700)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(msg, result.stderr.decode())
        self.closed()


if __name__ == "__main__":
    unittest.main()

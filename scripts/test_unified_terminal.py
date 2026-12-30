#!/usr/bin/env python3
"""Exercise both live controllers on one keyboard and one physical PTY."""
import json
import os
import pty
import re
import select
import shutil
import signal
import subprocess
import sys
import threading
import time
import unittest
from pathlib import Path

import test_agent_tui as agent
import test_terminal_mouse as mouse
import test_work_team_tui as work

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
        tools = [m for m in request["messages"] if m.get("role") == "tool"]
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        try:
            if tools and getattr(self.server, "hold_after_command", False):
                self.chunk({"content": "已收到第一次命令结果"})
                self.server.release.wait(timeout=40)
            elif tools:
                self.chunk({"content": "已收到工具结果"}, "stop")
            elif "LONG_AGENT" in text and "NEW_TURN" not in text:
                self.chunk({"content": "AGENT_FIRST · "})
                self.server.release.wait(timeout=40)
                self.chunk({"content": "AGENT_LAST"}, "stop")
            elif "SECOND_AUTO_TURN" in text:
                self.chunk({"content": "AUTO_SECOND_REPLY"}, "stop")
            elif "PM_ONLY" in text:
                self.chunk({"content": "PM_REPLY_COMPLETE"}, "stop")
            elif "CHECK_WRITE" in text:
                self.tool("write", dict(path="approval.txt", content="APPROVAL_SENTINEL"))
            elif "CHECK_COMMAND" in text:
                self.tool("bash", dict(command="printf '%s%s' OUT PUT_SENTINEL"))
            elif "SLEEP_COMMAND" in text:
                self.tool("bash", dict(command="echo $$ > sleep.pid && touch sleep-started.marker && exec sleep 30"))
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


@unittest.skipUnless(sys.platform.startswith("linux"), "Linux PTY server")
class AutoSessionBase(Shell):
    """普通 kiana（无参数）默认进入常驻终端：关窗后重开，按 Enter 接上。"""

    args = []
    env_changes = {"KIANA_KEEP_ALIVE": "1"}

    def start(self):
        self.terminals = self.root / "agent" / "terminals"
        self.reopening = None
        self.addCleanup(self.stop_broker)
        settings = self.root / "agent" / "settings.json"
        config = json.loads(settings.read_text())
        config["permissions"] = {"mode": "default"}
        settings.write_text(json.dumps(config))
        super().start()

    def terminate(self):
        if self.proc.poll() is None:
            self.proc.terminate()
            # A busy TUI can block shutdown while its PTY output is undrained.
            work.wait_for_pty_exit(self.proc, self.master, 10)

    def auto_name(self):
        socks = sorted(self.terminals.glob("*.sock"))
        self.assertEqual(len(socks), 1, socks)
        return socks[0].stem

    def expect(self, needle, timeout=12, *, raw=False):
        needles = (needle,) if isinstance(needle, str) else needle
        deadline = time.monotonic() + timeout
        data = bytearray()
        last_view = ""
        while time.monotonic() < deadline and self.proc.poll() is None:
            if not select.select([self.master], [], [], 0.1)[0]:
                continue
            try:
                part = os.read(self.master, 65536)
            except OSError:
                break
            if not part:
                break
            self.output += part
            data.extend(part)
            if raw:
                while (end := data.find(b"\n")) >= 0:
                    last_view = data[:end].decode(errors="replace")
                    if all(text in last_view for text in needles):
                        return last_view
                    del data[:end + 1]
                continue
            while (end := data.find(b"\x1b[?2026l")) >= 0:
                start = data.rfind(b"\x1b[?2026h", 0, end)
                if start >= 0:
                    frame = data[start:end].decode(errors="replace")
                    last_view = re.sub(r"\x1b\[[?0-9;>]*[A-Za-z~]", "", frame)
                    if all(text in last_view for text in needles):
                        return last_view
                del data[:end + len(b"\x1b[?2026l")]
        self.fail(f"Missing {needle!r} with exit {self.proc.poll()}. Last output: {last_view[-1000:]!r}")

    def expect_startup(self):
        if self.reopening is None:
            super().expect_startup()
        else:
            self.expect(("上次的任务还在进行", "按 Enter 接上"), raw=True)
            self.press("\r")
            self.reconnected_view = self.expect(self.reopening)

    def reconnect(self, expected="Kiana Agent"):
        self.reopening = expected
        try:
            self.launch_agent()
            return self.reconnected_view
        finally:
            self.reopening = None

    def close_window(self):
        self.proc.kill()
        self.proc.wait(timeout=5)

    def terminal(self, *args):
        return subprocess.run([*self.cli[:2], "terminal", *args], cwd=self.project,
                              env=self.env, capture_output=True, text=True, timeout=10)

    def stop_broker(self):
        for sock in self.terminals.glob("*.sock"):
            if sock.exists():
                self.terminal("--stop", "--name", sock.stem)
            self.wait_clean(sock.stem)

    def wait_clean(self, name):
        artifacts = [self.terminals / f"{name}.{ext}" for ext in ("sock", "json", "lock", "json.lock")]
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            if not any(path.exists() for path in artifacts) and self.session_processes(name) == (0, 0):
                return
            time.sleep(0.05)
        self.assertEqual(self.session_processes(name), (0, 0))
        self.assertEqual([path for path in artifacts if path.exists()], [])

    def session_meta(self, name):
        try:
            return json.loads((self.terminals / f"{name}.json").read_text())
        except (OSError, ValueError):
            return {}

    def wait_meta(self, name, field, value, timeout=5):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if self.session_meta(name).get(field) == value:
                return
            time.sleep(0.05)
        self.fail(f"状态文件 {field} 不是 {value!r}")

    def session_processes(self, name):
        brokers = children = 0
        for entry in os.listdir("/proc"):
            if not entry.isdigit():
                continue
            try:
                with open(f"/proc/{entry}/cmdline", "rb") as file:
                    cmdline = file.read()
                with open(f"/proc/{entry}/environ", "rb") as file:
                    environ = file.read()
            except OSError:
                continue
            if name.encode() not in cmdline and name.encode() not in environ:
                continue
            if b"KIANA_TERMINAL_CHILD=1" in environ:
                children += 1
            elif b"--local-server" in cmdline:
                brokers += 1
        return brokers, children

    def approve_sleep_command(self, timeout=10):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            self.press("1")
            self.press("\r")
            work.drain_pty(self.master, lambda: (self.project / "sleep-started.marker").exists(),
                           time.monotonic() + 0.5)
            if (self.project / "sleep-started.marker").exists():
                return
        self.fail("批准 SLEEP_COMMAND 后 sleep 没有启动")

    def wait_sleep_pid(self, timeout=10):
        # The PID written by the command is inside bubblewrap's PID namespace.
        # Resolve it through NSpid and the live terminal child's descendant tree.
        deadline = time.monotonic() + timeout
        child = self.session_meta(self.auto_name())["child_pid"]
        while time.monotonic() < deadline:
            try:
                inner_pid = int((self.project / "sleep.pid").read_text().strip())
            except (OSError, ValueError):
                time.sleep(0.05)
                continue
            processes = {}
            for entry in os.listdir("/proc"):
                if not entry.isdigit():
                    continue
                try:
                    status = Path(f"/proc/{entry}/status").read_text()
                    fields = dict(line.split(":", 1) for line in status.splitlines() if ":" in line)
                    processes[int(entry)] = (int(fields["PPid"]),
                                             [int(pid) for pid in fields["NSpid"].split()])
                except (OSError, KeyError, ValueError):
                    continue
            for pid, (_, namespace_pids) in processes.items():
                if namespace_pids[-1] != inner_pid:
                    continue
                ancestor = pid
                while ancestor in processes and ancestor != child:
                    ancestor = processes[ancestor][0]
                if ancestor != child:
                    continue
                try:
                    if Path(f"/proc/{pid}/cmdline").read_bytes() == b"sleep\x0030\x00":
                        return pid, os.getpgid(pid)
                except (OSError, ProcessLookupError):
                    pass
            work.drain_pty(self.master, lambda: False, min(deadline, time.monotonic() + 0.05))
        self.fail("sleep 进程没有启动或无法解析宿主 PID")

    def assert_gone(self, pid, timeout=5, *, pgid=None):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            try:
                os.kill(pid, 0)
            except ProcessLookupError:
                break
            time.sleep(0.05)
        else:
            self.fail(f"停止后 {timeout} 秒内进程 {pid} 还在")
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            try:
                os.killpg(pid if pgid is None else pgid, 0)
            except ProcessLookupError:
                break
            time.sleep(0.05)
        else:
            self.fail(f"停止后 {timeout} 秒内进程组 {pgid if pgid is not None else pid} 还在")

    def kill_child(self, name):
        child = self.session_meta(name)["child_pid"]
        os.kill(child, signal.SIGKILL)
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline and self.session_processes(name) != (0, 0):
            time.sleep(0.05)
        self.assertEqual(self.session_processes(name), (0, 0), "被杀的子进程和 broker 应一起退出")

    def wait_view(self, *needles, timeout=12):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            view = "".join(self.rows().values())
            if all(needle in view for needle in needles):
                return view
            if select.select([self.master], [], [], 0.1)[0]:
                try:
                    self.output += os.read(self.master, 65536)
                except OSError:
                    break
        self.fail(f"屏幕上缺少 {needles!r}：{''.join(self.rows().values())[-600:]!r}")

    def wait_session_record(self, marker, timeout=10):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if any(marker in path.read_bytes() for path in self.root.rglob("*.jsonl")):
                return
            time.sleep(0.05)
        self.fail(f"会话记录里没有 {marker!r}")

    def session_pids(self, name):
        pids = set()
        for entry in os.listdir("/proc"):
            if not entry.isdigit():
                continue
            try:
                with open(f"/proc/{entry}/cmdline", "rb") as file:
                    cmdline = file.read()
                with open(f"/proc/{entry}/environ", "rb") as file:
                    environ = file.read()
            except OSError:
                continue
            if name.encode() in cmdline or name.encode() in environ:
                pids.add(int(entry))
        return pids

    def session_zombies(self, name):
        parents = self.session_pids(name)
        zombies = []
        for entry in os.listdir("/proc"):
            if not entry.isdigit():
                continue
            try:
                with open(f"/proc/{entry}/stat", "rb") as file:
                    fields = file.read().rsplit(b")", 1)[-1].split()
            except OSError:
                continue
            if len(fields) >= 2 and fields[0] == b"Z" and int(fields[1]) in parents:
                zombies.append(int(entry))
        return zombies


class AutoSession(AutoSessionBase):
    def test_fifty_empty_window_closes_remove_broker_and_child(self):
        name = self.auto_name()
        for attempt in range(50):
            self.assertEqual(self.session_processes(name), (1, 1), f"第 {attempt + 1} 次")
            self.close_window()
            self.wait_clean(name)
            if attempt < 49:
                self.launch_agent()

    def test_close_window_keeps_draft(self):
        self.key("关窗草稿", "关窗草稿")
        self.close_window()
        self.reconnect(("Kiana Agent", "关窗草稿"))
        self.assertFalse(self.requests)
        self.key("\x15", "描述任务")
        self.quit()

    def test_close_window_keeps_message_and_reply(self):
        self.send("NEW_TURN", "AGENT_NEW_COMPLETE")
        self.close_window()
        self.reconnect(("Kiana Agent", "NEW_TURN", "AGENT_NEW_COMPLETE"))
        self.assertEqual(len(self.requests), 1)
        self.wait_meta(self.auto_name(), "status", "done")
        self.quit()

    def test_close_window_keeps_command_output(self):
        self.send("CHECK_COMMAND", "请求运行命令")
        self.approve("1", "已收到工具结果")
        self.assertIn("OUTPUT_SENTINEL", "".join(self.rows().values()))
        self.assertEqual(len(self.requests), 2)
        self.close_window()
        self.reconnect(("Kiana Agent", "OUTPUT_SENTINEL"))
        self.assertEqual(len(self.requests), 2)
        self.wait_meta(self.auto_name(), "status", "done")
        self.quit()

    def test_completed_command_stays_successful_after_window_close(self):
        self.send("CHECK_COMMAND", "请求运行命令")
        self.approve("1", "已收到工具结果")
        self.close_window()
        view = self.reconnect(("Kiana Agent", "OUTPUT_SENTINEL", "已收到工具结果"))
        self.assertNotIn("结果未知", view)
        self.assertNotIn("工具报错", view)
        self.assertNotIn("未执行", view)
        self.assertNotIn("上次在这里中断", view)
        self.assertEqual(len(self.requests), 2)
        self.wait_meta(self.auto_name(), "status", "done")
        self.quit()

    def test_interrupted_auto_session_shows_completed_receipt(self):
        name = self.auto_name()
        self.server.hold_after_command = True
        self.send("CHECK_COMMAND", "请求运行命令")
        self.approve("1", "已收到第一次命令结果")
        self.kill_child(name)
        self.args = ["--continue"]
        self.launch_agent()
        view = self.wait_view("上次在这里中断", "已有成功回执")
        self.assertNotIn("结果未知", view)
        self.assertNotIn("工具报错", view)
        self.assertNotIn("未执行", view)
        self.send("/recover discard", "已停止之前的任务")
        self.quit()

    def test_interrupted_auto_session_after_command_shows_unknown(self):
        name = self.auto_name()
        self.send("SLEEP_COMMAND", ("请求运行命令", "运行命令前确认"))
        self.approve_sleep_command()
        sleep_pid, sleep_pgid = self.wait_sleep_pid()
        self.wait_session_record(b"kiana.tool-dispatch")
        self.kill_child(name)
        self.args = ["--continue"]
        self.launch_agent()
        view = self.wait_view("上次在这里中断", "结果未知，请核对")
        self.assertNotIn("已有成功回执", view)
        self.assert_gone(sleep_pid, pgid=sleep_pgid)
        self.send("/recover discard", "已停止之前的任务")
        self.quit()

    def test_interrupted_auto_session_after_approval_wait_shows_not_executed(self):
        name = self.auto_name()
        self.send("CHECK_WRITE", "APPROVAL_SENTINEL")
        self.wait_meta(name, "status", "waiting")
        self.kill_child(name)
        self.args = ["--continue"]
        self.launch_agent()
        view = self.wait_view("上次在这里中断", "未执行")
        self.assertNotIn("已有成功回执", view)
        self.assertFalse((self.project / "approval.txt").exists())
        self.send("/recover discard", "已停止之前的任务")
        self.quit()

    def test_detached_approval_waits_for_the_user(self):
        name = self.auto_name()
        self.send("CHECK_WRITE", "APPROVAL_SENTINEL")
        self.wait_meta(name, "status", "waiting")
        self.close_window()
        self.assertFalse((self.project / "approval.txt").exists())
        deadline = time.monotonic() + 3
        while time.monotonic() < deadline and self.session_meta(name).get("attached"):
            time.sleep(0.05)
        self.assertFalse(self.session_meta(name).get("attached"))
        listed = self.terminal("--list")
        self.assertIn("等你确认", listed.stdout)
        self.assertIn("未连接", listed.stdout)
        self.reconnect("APPROVAL_SENTINEL")
        self.assertFalse((self.project / "approval.txt").exists())
        self.approve("1", "已收到工具结果")
        self.assertEqual((self.project / "approval.txt").read_text(), "APPROVAL_SENTINEL")
        self.assertEqual(len(self.requests), 2)
        self.wait_meta(name, "status", "done")
        self.quit()

    def test_list_and_stop_end_the_auto_session(self):
        name = self.auto_name()
        listed = self.terminal("--list")
        self.assertEqual(listed.returncode, 0, listed.stderr)
        self.assertIn(name, listed.stdout)
        self.assertIn("kiana-project", listed.stdout)
        self.assertIn("已连接", listed.stdout)
        stopped = self.terminal("--stop", "--name", name)
        self.assertEqual(stopped.returncode, 0, stopped.stderr)
        code, _ = work.wait_for_pty_exit(self.proc, self.master, 8)
        self.assertEqual(code, 0)
        deadline = time.monotonic() + 3
        while list(self.terminals.glob("*.sock")) and time.monotonic() < deadline:
            time.sleep(0.05)
        self.assertEqual(list(self.terminals.glob("*.sock")), [])
        self.assertIn("没有后台终端", self.terminal("--list").stdout)

    def test_stop_after_sleep_command_leaves_no_process(self):
        name = self.auto_name()
        self.send("SLEEP_COMMAND", ("请求运行命令", "运行命令前确认"))
        self.approve_sleep_command()
        sleep_pid, sleep_pgid = self.wait_sleep_pid()
        child = self.session_meta(name)["child_pid"]
        stopped = self.terminal("--stop", "--name", name)
        self.assertEqual(stopped.returncode, 0, stopped.stderr)
        self.assert_gone(sleep_pid, pgid=sleep_pgid)
        self.assert_gone(child)
        code, _ = work.wait_for_pty_exit(self.proc, self.master, 8)
        self.assertEqual(code, 0)

    def test_ten_window_closes_keep_one_broker_and_one_tui(self):
        name = self.auto_name()
        for turn in range(10):
            self.key(f"轮次{turn}", f"轮次{turn}")
            self.close_window()
            self.reconnect(("Kiana Agent", f"轮次{turn}"))
            self.assertEqual(self.session_processes(name), (1, 1), f"第 {turn} 轮")
            self.assertEqual(self.session_zombies(name), [], f"第 {turn} 轮僵尸")
        self.key("\x15", "描述任务")
        self.quit()
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline and self.session_processes(name) != (0, 0):
            time.sleep(0.05)
        self.assertEqual(self.session_processes(name), (0, 0))
        self.assertEqual(self.session_zombies(name), [])
        self.assertEqual(self.session_pids(name), set())
        self.assertFalse((self.terminals / f"{name}.sock").exists())
        self.assertFalse((self.terminals / f"{name}.json").exists())
        self.assertFalse((self.terminals / f"{name}.lock").exists())
        self.assertFalse((self.terminals / f"{name}.json.lock").exists())

    def test_ctrl_d_busy_continue_in_background(self):
        self.send("LONG_AGENT", "AGENT_FIRST")
        self.press("\x04")
        self.expect(("还有任务在运行", "在后台继续"))
        self.press("\r")
        code, _ = work.wait_for_pty_exit(self.proc, self.master, 8)
        self.assertEqual(code, 0)
        self.reconnect()
        self.server.release.set()
        self.expect("AGENT_LAST")
        self.assertEqual(len(self.requests), 1)
        self.wait_meta(self.auto_name(), "status", "done")
        self.quit()

    def test_ctrl_d_busy_stop_choice_ends_the_session(self):
        self.send("SLEEP_COMMAND", ("请求运行命令", "运行命令前确认"))
        self.approve_sleep_command()
        sleep_pid, sleep_pgid = self.wait_sleep_pid()
        self.press("\x04")
        self.expect("还有任务在运行")
        self.press("2")
        self.press("\r")
        code, _ = work.wait_for_pty_exit(self.proc, self.master, 8)
        self.assertEqual(code, 0)
        self.assert_gone(sleep_pid, pgid=sleep_pgid)
        deadline = time.monotonic() + 5
        while list(self.terminals.glob("*.sock")) and time.monotonic() < deadline:
            time.sleep(0.05)
        self.assertEqual(list(self.terminals.glob("*.sock")), [])

    def test_ctrl_d_busy_cancel_keeps_the_task(self):
        self.send("LONG_AGENT", "AGENT_FIRST")
        self.press("\x04")
        self.expect("还有任务在运行")
        self.press("\x1b")
        self.expect("AGENT_FIRST")
        self.server.release.set()
        self.expect("AGENT_LAST")
        self.assertEqual(len(self.requests), 1)
        self.wait_meta(self.auto_name(), "status", "done")
        self.quit()

    def test_ctrl_d_on_approval_card_offers_three_choices(self):
        name = self.auto_name()
        self.send("CHECK_WRITE", "APPROVAL_SENTINEL")
        self.wait_meta(name, "status", "waiting")
        self.press("\x04")
        self.expect(("还有任务在运行", "在后台继续", "取消"))
        self.press("\x1b")
        self.expect("APPROVAL_SENTINEL")
        self.assertFalse((self.project / "approval.txt").exists())
        self.press("\x04")
        self.expect("还有任务在运行")
        self.press("2")
        self.press("\r")
        code, _ = work.wait_for_pty_exit(self.proc, self.master, 8)
        self.assertEqual(code, 0)
        self.assertFalse((self.project / "approval.txt").exists())
        deadline = time.monotonic() + 5
        while list(self.terminals.glob("*.sock")) and time.monotonic() < deadline:
            time.sleep(0.05)
        self.assertEqual(list(self.terminals.glob("*.sock")), [])

    def test_work_tab_busy_ctrl_d_offers_three_choices(self):
        self.key(SWITCH, "Kiana Work")
        self.press("?")
        self.expect("帮助 · 输入搜索")
        self.press("\x04")
        self.expect(("还有任务在运行", "在后台继续", "取消"))
        self.press("\x1b")
        self.expect("帮助 · 输入搜索")
        self.press("\x04")
        self.expect("还有任务在运行")
        self.press("1")
        self.press("\r")
        code, _ = work.wait_for_pty_exit(self.proc, self.master, 8)
        self.assertEqual(code, 0)
        self.assertTrue(list(self.terminals.glob("*.sock")))


class AutoSessionExpiry(AutoSessionBase):
    env_changes = {**AutoSessionBase.env_changes, "KIANA_TERMINAL_IDLE_TIMEOUT_SECS": "1"}

    def test_hidden_active_task_completes_before_idle_expiry(self):
        name = self.auto_name()
        self.send("LONG_AGENT", "AGENT_FIRST")
        self.key(SWITCH, "Kiana Work")
        self.wait_meta(name, "status", "working")
        self.close_window()
        self.wait_meta(name, "attached", False)
        self.server.release.set()
        self.assertTrue(self.server.finished.wait(5))
        self.wait_session_record(b"AGENT_LAST")
        self.wait_clean(name)

    def test_hidden_stashed_work_draft_can_reconnect(self):
        name = self.auto_name()
        self.key(SWITCH, "Kiana Work")
        self.key("Work draft sentinel", "Work draft sentinel")
        self.key("\x13", "取回暂存")
        self.key(SWITCH, "Kiana Agent")
        self.wait_meta(name, "status", "draft")
        self.close_window()
        self.wait_meta(name, "attached", False)
        self.reconnect()
        self.key(SWITCH, "取回暂存")
        self.key("\x13", "Work draft sentinel")
        self.key("\x15", "和管家聊聊")
        self.quit()


class AutoSessionArgs(AutoSessionBase):
    args = ["--model", "local-second"]

    def test_model_argument_reaches_the_child_and_survives_reopen(self):
        name = self.auto_name()
        cmdline = Path(f"/proc/{self.session_meta(name)['child_pid']}/cmdline").read_bytes()
        self.assertIn(b"--model", cmdline)
        self.assertIn(b"local-second", cmdline)
        self.send("NEW_TURN", "AGENT_NEW_COMPLETE")
        self.assertEqual(self.requests[-1]["model"], "local-second")
        self.wait_meta(name, "status", "done")
        self.close_window()
        self.reconnect()
        self.send("SECOND_AUTO_TURN", "AUTO_SECOND_REPLY")
        self.assertEqual(len(self.requests), 2)
        self.assertEqual(self.requests[-1]["model"], "local-second")
        self.wait_meta(name, "status", "done")
        self.quit()


class AutoSessionDashDash(AutoSessionBase):
    args = ["--", "DASH_MESSAGE"]

    def test_double_dash_message_is_passed_to_the_child(self):
        self.wait_view("AGENT_NEW_COMPLETE")
        self.assertIn("DASH_MESSAGE", json.dumps(self.requests[-1]["messages"]))
        self.wait_meta(self.auto_name(), "status", "done")
        self.quit()


if __name__ == "__main__":
    unittest.main()

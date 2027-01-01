#!/usr/bin/env python3
"""Drive the real native Work TUI on a disposable POSIX pseudoterminal."""
from __future__ import annotations

import fcntl
import json
import os
import pty
import re
import select
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time
import unittest
from http.client import HTTPConnection
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from try_personal_desk import local_binary


def complete_paint(data):
    """Read through the synchronized paint, even when a PTY splits it at 4 KiB."""
    return data.rfind(b"\x1b[?2026l") > data.rfind(b"\x1b[?2026h")


def drain_pty(master, done, deadline):
    """Act like a terminal while waiting for a non-screen event.

    Work keeps painting while an independent worker runs. Without a reader
    the kernel's PTY buffer can fill and block even the final cursor restore.
    """
    frames = bytearray()
    while not done() and time.monotonic() < deadline:
        if not select.select([master], [], [], 0.05)[0]:
            continue
        try:
            block = os.read(master, 65536)
        except OSError:
            break
        if not block:
            break
        frames.extend(block)
    return bytes(frames)


def wait_for_pty_exit(proc, master, timeout):
    deadline = time.monotonic() + timeout
    frames = drain_pty(master, lambda: proc.poll() is not None, deadline)
    return proc.wait(timeout=max(0.1, deadline - time.monotonic())), frames


class Stub(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["content-length"])))
        self.server.requests.append(request)
        text = json.dumps(request["messages"], ensure_ascii=False)
        answer = "网页专属回复" if "WEB_ONLY" in text else ("终端确认稿" if "WEEKEND" in text else "已收到管家消息")
        if "Form a flat Work team" in text:
            answer = json.dumps(dict(reply="可并行交付", plan=dict(
                name="发布小组", goal="发布说明", lead="编辑", packages=[
                    dict(owner="编辑", output="更新公告", check="标出用户变化"),
                    dict(owner="测试", output="兼容报告", check="提供版本号")])), ensure_ascii=False)
        if "Form a flat Work team" in text and "CHANGE_TO_ONE" in text:
            answer = json.dumps(dict(reply="只保留编辑", plan=dict(
                name="发布小组", goal="发布说明", lead="编辑", packages=[
                    dict(owner="编辑", output="更新公告", check="标出用户变化")])), ensure_ascii=False)
        if "Staff only this existing Work package" in text:
            answer = json.dumps(dict(reply="补充来源", packages=[
                dict(owner="编辑助理", output="引用表", check="注明出处")]), ensure_ascii=False)
        if "Act as a Sub-PM reporting" in text:
            answer = json.dumps(dict(reply="汇总已就绪，请确认。"), ensure_ascii=False)
        if "Help the user teach this member" in text:
            answer = json.dumps(dict(reply="补充标准", duty="独立分析问题", standard="交付三条用例",
                                     resource=dict(name="交付规则", text="包含适用条件")), ensure_ascii=False)
        if "Act as the personal PM for this team" in text:
            answer = json.dumps(dict(reply="可单人完成", suggestion=dict(role="product", goal="独立分析")),
                                ensure_ascii=False)
        chunk = dict(id="work-terminal", model="local-test", created=0, object="chat.completion.chunk",
                     choices=[dict(index=0, delta={"role": "assistant", "content": answer}, finish_reason="stop")],
                     usage={"prompt_tokens": 11, "completion_tokens": 2, "total_tokens": 13})
        if getattr(self.server, "site", False):
            names = {item["function"]["name"] for item in request.get("tools", [])}
            choice = chunk["choices"][0]
            if "dispatch_project" in names and "CARD_TEST" in text:
                if any(m["role"] == "tool" for m in request["messages"]):
                    choice["delta"]["content"] = "请核对派工卡"
                else:
                    proposal = dict(project="gallery", objective="核对相册说明",
                                    acceptance_criteria=["file:README.md exists"],
                                    deliverable="核对报告", out_of_scope=[])
                    if getattr(self.server, "account_format", False):
                        proposal.update(access="read", network=False, reason="登记的相册项目")
                        proposal["acceptanceCriteria"] = proposal.pop("acceptance_criteria")
                    choice.update(finish_reason="tool_calls", delta={"tool_calls": [dict(
                        index=0, id="propose", type="function",
                        function=dict(name="dispatch_project", arguments=json.dumps(proposal)))]})
            elif "read" in names:
                if hasattr(self.server, "worker_started"):
                    self.server.worker_started.set()
                    self.server.worker_continue.wait(timeout=30)
                actions = getattr(self.server, "approval_actions", [])
                replies = [m for m in request["messages"] if m["role"] == "tool"]
                if len(replies) < len(actions):
                    name, args = actions[len(replies)]
                    self.server.ask_started.set()
                    choice.update(finish_reason="tool_calls", delta={"tool_calls": [dict(
                        index=0, id=f"action-{len(replies)}", type="function",
                        function=dict(name=name, arguments=json.dumps(args)))]})
                elif replies:
                    choice["delta"]["content"] = "PRIVATE_SITE_RESULT"
                else:
                    choice.update(finish_reason="tool_calls", delta={"tool_calls": [dict(
                        index=0, id="inspect", type="function",
                        function=dict(name="read", arguments=json.dumps(dict(path="README.md"))))]})
            elif "Fulfill only this step" in text:
                choice["delta"]["content"] = "现场报告" if "验收通过" in text else "核对说明即可"
            elif "只出计划" in text and not names:
                choice["delta"]["content"] = "计划先核对文件"
            elif "dispatch_project" not in names:
                plan = dict(action="dispatch", steps=["核对文件"])
                if self.server.escalate:
                    plan = dict(action="escalate", category="scope", reason="PRIVATE_SITE_QUESTION")
                    self.server.escalate = False
                choice["delta"]["content"] = json.dumps(plan)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        self.wfile.write(("data: " + json.dumps(chunk) + "\n\ndata: [DONE]\n\n").encode())


class Desk(unittest.TestCase):
    def setUp(self):
        profile = tempfile.TemporaryDirectory()
        self.addCleanup(profile.cleanup)
        root = self.root = Path(profile.name)
        agent = root / "agent"
        agent.mkdir(mode=0o700)
        self.server = server = ThreadingHTTPServer(("127.0.0.1", 0), Stub)
        self.requests = server.requests = []
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        provider = dict(api="openai-completions", baseUrl=f"http://127.0.0.1:{server.server_port}/v1",
                        apiKey="test-key", models=[dict(id="local-test", name="Local", input=["text"],
                                                       contextWindow=64000, maxTokens=2048)])
        (agent / "models.json").write_text(json.dumps({"providers": {"fixture": provider}}))
        (agent / "settings.json").write_text(json.dumps(dict(defaultProvider="fixture", defaultModel="local-test")))
        binary = Path(os.environ.get("KIANA_TEST_BIN") or local_binary()).resolve()
        self.cli = [binary, "--offline", "work"]
        # 普通 kiana 默认常驻；这些旧 PTY 用例显式关掉，走原来关窗就停的路径。
        self.env = dict(PATH=os.environ["PATH"], HOME=str(root), USERPROFILE=str(root), LANG="C.UTF-8", KIANA_LANG="zh",
                        KIANA_CODING_AGENT_DIR=str(agent), KIANA_CONTINUITY_DIR=str(root / "state"),
                        KIANA_CODEX_BIN=str(root / "absent"), TERM="xterm-256color",
                        KIANA_OFFLINE="1", KIANA_TELEMETRY="0", OTEL_SDK_DISABLED="true",
                        KIANA_KEEP_ALIVE="0")
        self.start()

    def start(self):
        self.master, slave = pty.openpty()
        self.addCleanup(os.close, self.master)
        self.size(30, 102)
        self.proc = subprocess.Popen(self.cli, env=self.env, cwd=self.root, stdin=slave, stdout=slave, stderr=slave)
        os.close(slave)
        self.addCleanup(self.terminate)
        self.expect("私人管家")

    def size(self, rows, cols):
        fcntl.ioctl(self.master, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))

    def terminate(self):
        if self.proc.poll() is None:
            self.proc.terminate()
            self.proc.wait(timeout=10)

    def press(self, data):
        os.write(self.master, data.encode())

    def quit(self, key="\x04"):
        self.press(key)
        code, _ = wait_for_pty_exit(self.proc, self.master, 10)
        self.assertEqual(code, 0)

    def expect(self, needle, timeout=12):
        limit = time.monotonic() + timeout
        buf = b""
        while time.monotonic() < limit and self.proc.poll() is None:
            if not select.select([self.master], [], [], 0.1)[0]:
                continue
            try:
                buf += os.read(self.master, 65536)
            except OSError:
                break
            if not complete_paint(buf):
                continue
            text = re.sub(r"\x1b\[[?0-9;>]*[A-Za-z~]", "", buf.decode(errors="replace"))
            if needle in text:
                return text
        output = re.sub(r"#[0-9a-f]{16,}", "#[private]", buf[-2200:].decode(errors="replace"))
        self.fail(f"{needle} not displayed. Exit {self.proc.poll()}. Last output {output}")

    def key(self, data, title):
        self.press(data)
        return self.expect(title)

    def create_team(self):
        self.key("\x1b[18~", "产品研发组")
        self.key("\r", "创建产品研发组")
        self.key("\r", "需求评审")

    def open_companion(self):
        self.size(32, 140)
        self.key("/web", "Enter 执行")
        launch = self.key("\r", "按 C 复制")
        match = re.search(r"http://127\.0\.0\.1:(\d+)/#([0-9a-f]{64})", launch)
        self.assertTrue(match)
        port, key = match.groups()

        def call(route="desk", data=None, want=200):
            http = HTTPConnection("127.0.0.1", int(port), timeout=6)
            try:
                http.request("GET" if data is None else "POST", "/api/" + route,
                             None if data is None else json.dumps(data),
                             {"Authorization": "Bearer " + key, "Content-Type": "application/json",
                              "Origin": "http://127.0.0.1:" + port})
                result = http.getresponse()
                self.assertEqual(result.status, want)
                return json.loads(result.read()) if want < 400 else None
            finally:
                http.close()

        return call, key

    def work_document(self, command, marker):
        return self.key("\x1b[200~/work " + command + "\x1b[201~\r", marker)

    def test_local_reminder_reschedule_restart_and_withdrawal(self):
        from datetime import datetime, timedelta
        day = (datetime.now() + timedelta(days=2)).strftime("%Y-%m-%d")
        self.work_document("agenda add - collect-pass", "已更新个人安排 #1")
        self.work_document("agenda", "collect-pass")
        self.work_document("agenda remind 1 " + day + " 09:00", "已更新个人安排 #1")
        self.work_document("agenda", "待提醒 " + day + " 09:00")
        self.work_document("agenda remind 1 off", "已更新个人安排 #1")
        path, = self.root.rglob("personal-agenda.json")
        self.assertIsNone(json.loads(path.read_text())["items"][0].get("reminder"))
        self.work_document("agenda", "collect-pass")
        self.work_document("agenda remind 1 " + day + " 12:15", "已更新个人安排 #1")
        self.quit()
        # Only the isolated profile is touched. Advance its trigger time
        # without depending on the minute at which this test starts.
        data = json.loads(path.read_text())
        reminder = data["items"][0]["reminder"]
        self.assertEqual(reminder["status"], "pending")
        reminder["at"] = int(time.time()) - 1
        path.write_text(json.dumps(data))
        self.start()
        self.expect("待办提醒 #1")
        claimed = path.read_bytes()
        self.assertEqual(json.loads(claimed)["items"][0]["reminder"]["status"], "claimed")
        self.quit()
        self.start()
        self.work_document("agenda", "已认领提醒")
        self.assertEqual(path.read_bytes(), claimed)
        self.work_document("agenda done 1", "已更新个人安排 #1")
        self.assertIsNone(json.loads(path.read_text())["items"][0].get("reminder"))
        self.assertFalse(self.requests)
        self.quit()

    def test_optional_project_brief_prompt_does_not_start_a_turn(self):
        self.work_document("profile report-prompt on", "简报样式提示 已参加")
        self.work_document("portfolio", "跨项目工作台")
        self.setup_site()
        self.site_cli("dispatch", "gallery", "核对项目", "--accept", "file:README.md exists")
        for _ in range(2):
            screen = self.work_document("portfolio gallery", "核对项目")
            self.assertNotIn("你已经查看过几份项目简报", screen)
            self.key("\x1b", "跨项目工作台")
        self.work_document("portfolio gallery", "你已经查看过几份项目简报")
        self.key("3", "本机汇报风格已保存")
        self.work_document("portfolio gallery", "验收要求 file:README.md exists")
        self.work_document("profile", "detailed（已设置）")
        self.work_document("profile reset", "balanced（未设置）")
        self.assertEqual(self.tickets()[0]["state"], "queued")
        self.assertFalse(self.requests)
        self.quit()

    def test_companion_shares_the_report_but_cannot_launch_a_terminal_card(self):
        call, _ = self.open_companion()
        self.key("\x1bOP", "和管家聊聊")
        self.linked_desk()
        desk = call()
        self.assertTrue(desk["dispatch"])
        self.assertIsNone(desk["execution"])
        card = call("dispatch", dict(action="preview", revision=desk["revision"]))
        self.assertTrue(card["card"]["linked"])
        self.assertIsNone(card["policy"])
        call("dispatch", dict(action="resolve", revision=card["revision"], token=card["token"],
                              choice="start"), 409)
        self.assertFalse(self.tickets())

        self.press("\r")
        self.expect("系统 · gallery · 已通过验收", 45)
        before = len(self.requests)
        state = call()
        row, = state["portfolio"]["tickets"]
        event, = row["activity"]["reports"]
        self.assertEqual((event["state"], event["read"]), ("accepted", False))
        self.assertNotIn("PRIVATE_SITE_RESULT", json.dumps(state))
        self.assertEqual(row["activity"], self.tickets()[0]["activity"])
        self.key("\x1bOQ", "近 7 天已交付 1")
        self.key("\r", "工单详情")
        self.key("a", "已标为已读")
        updated, = call()["portfolio"]["tickets"]
        self.assertEqual(updated["activity"]["reports"], [dict(event, read=True)])
        self.assertEqual(updated["state"], "accepted")
        self.assertEqual(len(self.requests), before)

    def test_browser_shares_one_writer_with_the_terminal(self):
        self.setup_site()
        self.server.site = False
        self.open_authorized()
        call, key = self.open_companion()

        def settled():
            # The TUI shows streamed text before the shared desk commits it.
            limit = time.monotonic() + 10
            while time.monotonic() < limit:
                state = call()
                if state["pending"] is None:
                    return state
                time.sleep(0.03)
            self.fail("Desk did not settle after a streamed reply")

        start = call()
        self.assertIsNone(start["execution"])
        call("batch/preview", dict(revision=start["revision"], ids=[]), 404)
        self.key("\x1bOP", "和管家聊聊")
        self.key("\x1b[200~TERMINAL_ONLY\x1b[201~\r", "已收到管家消息")
        self.assertEqual(settled()["messages"][-1][0], "TERMINAL_ONLY")
        call("turn", dict(text="STALE_TAB", revision=start["revision"]), 409)
        call("turn", dict(text="WEB_ONLY", revision=call()["revision"]), 202)
        screen = self.expect("网页专属回复", 2)
        self.assertIn("WEB_ONLY", screen)
        self.assertEqual([x[0] for x in settled()["messages"]], ["TERMINAL_ONLY", "WEB_ONLY"])
        self.create_team()
        self.assertEqual(call("work")["teams"][0]["name"], "产品研发组")
        self.key("/web", "Enter 执行")
        self.key("\r", "按 C 复制")
        self.key("x", "网页已关闭")
        with self.assertRaises(OSError):
            call()
        self.key("\x1bOP", "WEB_ONLY")
        self.assertEqual(len(self.requests), 2)
        self.assertNotIn(key, json.dumps(self.requests))
        self.quit()
        for saved in (self.root / "agent").rglob("*.json*"):
            if saved.is_file():
                self.assertNotIn(key.encode(), saved.read_bytes())

    def test_return_home_from_a_selected_work_without_codex_or_a_model_turn(self):
        self.create_team()
        self.quit()

        def command(*args):
            return subprocess.run([*self.cli, *args], cwd=self.root, env=self.env, input="",
                                  capture_output=True, text=True, timeout=15)

        self.assertEqual(command("-p", "/work create 保留这项事务").returncode, 0)
        web = command("--web")
        self.assertEqual(web.returncode, 2, web.stderr)
        self.assertIn('kiana work -p "/work home"', web.stderr)
        self.assertIn("(active)", command("-p", "/work list").stdout)
        self.assertEqual(command("-p", "/work home").returncode, 0)
        restored = command("-p", "/work list").stdout
        self.assertIn("保留这项事务", restored)
        self.assertNotIn("(active)", restored)
        self.start()
        self.key("\x1bOS", "需求评审")
        self.assertFalse(self.requests)

    def test_isolated_team_tour_has_no_model_and_leaves_no_state(self):
        self.quit()
        self.cli = [sys.executable, Path(__file__).with_name("try_personal_desk.py").resolve(),
                    "--kiana", self.cli[0], "--team", "--tui"]
        self.env["TMPDIR"] = str(self.root)
        self.start()
        self.key("\x1b[18~", "相册交付组")
        self.key("\x1bOS", "需求评审")
        self.key("r", "运行流程")
        self.key("\r", "请先选择模型")
        self.key("\x1b", "需求评审")
        self.key("\x1b[17~", "gallery")
        self.key("\x1bOP", "尚未选择模型")
        self.quit()
        self.assertFalse(self.requests)
        self.assertFalse(list(self.root.glob("kiana-tour-*")))

    def test_project_setup_creates_a_read_only_reviewed_plan(self):
        project = self.root / "project"
        project.mkdir()
        subprocess.check_output([*self.cli, "link", "gallery"], env=self.env, cwd=project,
                                timeout=15, stdin=subprocess.DEVNULL)
        self.key("\x1b[18~", "项目交付")
        self.key("\x1b[F", "项目模板")
        self.key("\r", "创建项目交付团队")
        self.key("\r", "2 / 6")
        self.key("\x1b[200~现场验收组\x1b[201~\r", "3 / 6")
        self.key("\x1b[200~核对说明\x1b[201~\r", "4 / 6")
        self.key("\x1b[200~file:README.md exists\x1b[201~\x13", "已保存")
        self.quit()
        saved = json.loads(subprocess.check_output([*self.cli, "team", "--json"], cwd=self.root,
                                                   env=self.env, timeout=15, stdin=subprocess.DEVNULL))
        self.assertEqual(saved["teams"][0]["projects"], ["gallery"])
        steps = saved["teams"][0]["flows"][0]["steps"]
        self.assertEqual([s["review"] for s in steps], [True, False, True])
        self.assertEqual(steps[1]["checks"], ["file:README.md exists"])
        self.assertEqual(saved["teams"][0]["roles"][1]["tools"], ["read", "ls", "find", "grep"])
        self.assertEqual(saved["runs"], [])
        self.assertFalse(self.requests)

    def site_cli(self, *args):
        return subprocess.check_output([*self.cli[:3], *args], env=self.env, cwd=self.site,
                                       timeout=20, stdin=subprocess.DEVNULL)

    def setup_site(self, question=False):
        self.site = self.root / "gallery"
        self.site.mkdir()
        (self.site / "README.md").write_text("PRIVATE_SITE_SOURCE")
        for args in (("init", "-q"), ("add", "README.md"),
                     ("-c", "user.email=test@example.org", "-c", "user.name=Test", "commit", "-qm", "Gallery")):
            subprocess.check_call(["git", *args], env=self.env, cwd=self.site)
        self.server.site = True
        self.server.escalate = question
        self.site_cli("link", "gallery")
        self.site_cli("charter", "gallery", "--revision", "0", "--goal", "长期维护相册", "--constraint", "禁止公开相册", "--protect", "README.md")

    def open_authorized(self):
        self.quit()
        self.cli.extend(["--project-dir", str(self.site)])
        self.start()

    def linked_desk(self):
        # Register after launching the desk, from a separate project cwd.
        self.setup_site()
        return self.key("\x1b[200~请交给 gallery 核对说明 CARD_TEST\x1b[201~\r", "执行权限与预算")

    def tickets(self):
        return json.loads(self.site_cli("portfolio", "--json"))["tickets"]

    def test_account_proposal_contract_can_be_reviewed_locally(self):
        self.server.account_format = True
        self.size(42, 112)
        frame = self.linked_desk()
        self.assertIn("登记的相册项目", frame)
        self.assertIn("建议权限为只读", frame)
        self.assertEqual(self.tickets(), [])

    def test_dispatch_card_and_reports_from_another_directory(self):
        self.linked_desk()
        self.assertEqual(self.tickets(), [])
        self.assertEqual(len(self.requests), 2)
        self.press("\r")
        self.expect("已通过验收", 45)
        row, = self.tickets()
        self.assertEqual(row["state"], "accepted")
        self.assertEqual(len(row["activity"]["reports"]), 1)
        self.assertEqual(row["activity"]["reports"][0]["read"], False)
        before = len(self.requests)
        self.key("\x1bOQ", "近 7 天已交付 1")
        self.key("\r", "工单详情")
        self.key("r", "返工要求")
        self.key("\x1b[200~add-tests\x1b[201~\r", "修改要求")
        self.key("e", "add-tests")
        revised = self.key("\x1b[200~-only\x1b[201~\r", "修改要求")
        self.assertIn("add-tests-only", revised)
        self.assertIn("关联原工单", revised)
        self.assertEqual(self.tickets(), [row])
        self.assertEqual(len(self.requests), before)
        self.assertNotIn("PRIVATE_SITE_SOURCE", json.dumps(self.requests[:2]))
        self.key("\x1b", "工单详情")
        self.assertEqual(self.tickets(), [row])
        self.assertEqual(len(self.requests), before)
        self.key("a", "已标为已读")
        self.assertTrue(self.tickets()[0]["activity"]["reports"][0]["read"])
        self.assertEqual(len(self.requests), before)
        original, = self.tickets()
        self.key("r", "返工要求")
        self.key("\x1b[200~add-tests-only\x1b[201~\r", "修改要求")
        self.assertEqual(self.tickets(), [original])
        self.assertEqual(len(self.requests), before)
        deadline = time.monotonic() + 45
        self.press("\r")
        self.expect("已通过验收", 45)
        # The original ticket's identical report can still be on screen. Wait
        # for the rework ticket itself and its receipt, while draining the PTY
        # so an unconsumed repaint cannot block the worker's completion.
        rows = self.tickets()
        while time.monotonic() < deadline and self.proc.poll() is None:
            children = [ticket for ticket in rows if ticket["id"] != original["id"]]
            if (len(children) == 1 and children[0]["state"] == "accepted"
                    and len(children[0]["activity"]["reports"]) == 1):
                break
            drain_pty(self.master, lambda: self.proc.poll() is not None,
                      min(deadline, time.monotonic() + .2))
            rows = self.tickets()
        self.assertEqual(len(rows), 2)
        parent = next(ticket for ticket in rows if ticket["id"] == original["id"])
        child = next(ticket for ticket in rows if ticket["id"] != original["id"])
        self.assertEqual(parent, original)
        self.assertEqual(child["activity"]["parent"], original["id"])
        self.assertEqual(child["state"], "accepted")
        self.assertEqual(len(child["activity"]["reports"]), 1)
        self.assertGreater(len(self.requests), before)

    def test_confirmed_child_outlives_desk_and_only_reports_once(self):
        self.linked_desk()
        self.server.worker_started = threading.Event()
        self.server.worker_continue = threading.Event()
        self.addCleanup(self.server.worker_continue.set)
        self.press("\r")
        drain_pty(self.master, lambda: self.server.worker_started.is_set() or self.proc.poll() is not None,
                  time.monotonic() + 20)
        self.assertTrue(self.server.worker_started.is_set())
        row, = self.tickets()
        self.assertEqual(row["state"], "running")
        self.assertGreaterEqual(row["activity"]["startedAtMs"], row["createdAtMs"])
        self.quit()
        self.server.worker_continue.set()
        limit = time.monotonic() + 35
        while time.monotonic() < limit and self.tickets()[0]["state"] == "running":
            time.sleep(.2)
        row, = self.tickets()
        self.assertEqual(row["state"], "accepted")
        before = len(self.requests)
        self.start()
        self.key("\x1bOQ", "近 7 天已交付 1")
        self.key("\x1bOP", "系统 · gallery · 已通过验收")
        self.assertEqual(len(self.tickets()[0]["activity"]["reports"]), 1)
        self.assertEqual(len(self.requests), before)

    def test_a_hidden_dispatch_cannot_start_and_bypass_has_a_warning(self):
        settings = self.root / "agent" / "settings.json"
        config = json.loads(settings.read_text())
        config["permissions"] = {"mode": "bypass"}
        settings.write_text(json.dumps(config))
        self.setup_site()
        self.key("\x1b[200~请交给 gallery 核对说明 CARD_TEST\x1b[201~\r", "跳过权限检查")
        self.size(7, 21)
        self.expect("请放大终端")
        self.press("\r")
        self.key("\x1b", "已关闭派工卡")
        self.assertFalse(self.tickets())
        self.assertEqual(len(self.requests), 2)

    def test_edit_dispatch_is_a_local_draft(self):
        self.linked_desk()
        self.key("e", "请按以下要求调整派工卡")
        self.assertEqual(len(self.requests), 2)
        self.assertFalse(self.tickets())

    def test_plan_dispatch_can_only_send_a_read_only_turn(self):
        self.linked_desk()
        self.key("p", "核对文件")
        self.assertEqual(len(self.requests), 3)
        names = [tool["function"]["name"] for tool in self.requests[-1].get("tools", [])]
        self.assertNotIn("dispatch_project", names)
        self.assertNotIn("read", names)
        self.assertFalse(self.tickets())

    def test_dispatch_navigation_reopen_and_discard_never_start_work(self):
        self.linked_desk()
        pending = self.key("\x1bOQ", "派工卡待核对")
        self.assertIn("在做 0", pending)
        self.key("\r", "请用 /dispatch 重新核对当前草稿")
        self.assertEqual(self.tickets(), [])
        self.assertEqual(len(self.requests), 2)
        self.key("\x1bOP", "私人管家")
        self.key("/dispatch", "Enter 执行")
        self.key("\r", "执行权限与预算")
        self.key("\x1b", "没有启动执行")
        self.key("\x1bOQ", "暂无进行中的工作")
        self.assertEqual(self.tickets(), [])
        self.quit()
        self.start()
        self.key("\x1bOQ", "暂无进行中的工作")
        self.assertEqual(self.tickets(), [])
        self.assertEqual(len(self.requests), 2)

    def test_personal_confirmation_from_a_shared_project_keeps_dependents_waiting(self):
        self.setup_site()
        policy = "不向外部发布本次结果"
        check = "file:guide.txt exists"
        self.site_cli("charter", "gallery", "--revision", "1", "--goal", "长期维护相册", "--must-not", policy)
        self.site_cli("dispatch", "gallery", "撰写项目说明", "--accept", check)
        task, = self.tickets()
        self.site_cli("dispatch", "gallery", "核对交付", "--accept", check, "--after", task["id"])
        self.server.ask_started = threading.Event()
        self.server.approval_actions = [("write", {"path": "guide.txt", "content": "VERIFIED\n"})]
        with self.assertRaises(subprocess.CalledProcessError):
            self.site_cli("take", task["id"], "--permission-mode", "default", "--allow", "Write(./guide.txt)")
        self.assertEqual((self.site / "guide.txt").read_text(), "VERIFIED\n")
        before = next(row for row in self.tickets() if row["id"] == task["id"])
        self.assertEqual(before["state"], "needs_review")
        self.assertEqual(before["receipt"]["lifecycle"], "submitted")
        self.assertEqual(before["receipt"]["progress"]["checks"], "passed")
        requests = len(self.requests)
        self.quit()
        self.start()
        self.size(55, 164)
        self.key("\x1bOQ", "待你看")
        self.key("\r", "D 核对并收下")
        review = self.key("d", "依赖此工单的任务不会放行")
        for label in ("工具记录中的文件改动", "guide.txt", check, policy):
            self.assertIn(label, review)
        self.key("\r", "项目尚未验收，后续依赖仍需等待")
        rows = self.tickets()
        confirmed = next(row for row in rows if row["id"] == task["id"])
        dependent = next(row for row in rows if row["id"] != task["id"])
        self.assertEqual(confirmed["state"], "accepted_manual")
        self.assertEqual(confirmed["receipt"], before["receipt"])
        self.assertEqual(dependent["waitingFor"], [task["id"]])
        self.assertEqual(len(self.requests), requests)

    def test_f6_site_preview_clarification_and_private_reply(self):
        self.setup_site(question=True)
        self.site_cli("dispatch", "gallery", "持续维护相册，第一阶段请核对相册说明", "--accept", "file:README.md exists")
        self.key("\x1b[17~", "请核对相册说明")
        self.key("a", "未授权这个项目")
        self.open_authorized()
        self.key("\x1b[17~", "可核对接单")
        review = self.key("a", "Y 确认接单")
        self.assertIn("禁止公开相册", review)
        self.assertIn("file:README.md exists", review)
        self.assertFalse(self.requests)
        self.press("y")
        self.expect("若需答复问题", 35)
        self.press("a")
        self.expect("PRIVATE_SITE_QUESTION", 25)
        self.key("e", "答复现场问题")
        self.key("\x1b[200~PRIVATE_SITE_DECISION\x1b[201~\r", "答复尚未发出")
        self.assertEqual(len(self.requests), 1)
        self.press("y")
        self.expect("项目验收通过", 35)
        self.press("v")
        self.expect("PRIVATE_SITE_RESULT", 25)
        home = self.key("\x1bOP", "私人管家")
        self.assertNotIn("PRIVATE_SITE", home)
        self.assertNotIn(b"PRIVATE_SITE", self.site_cli("portfolio", "--json"))
        self.assertIn("PRIVATE_SITE_DECISION", json.dumps(self.requests, ensure_ascii=False))

    def test_f6_short_team_job_returns_from_a_direct_worker(self):
        self.setup_site(question=True)
        self.site_cli("team", "delivery", "gallery", "核实说明文件", "--accept", "file:README.md exists")
        self.open_authorized()
        self.key("\x1bOS", "项目交付")
        self.key("r", "本次目标")
        self.key("\r", "任务已入队")
        self.expect("Y 确认", 20)
        self.assertEqual(json.loads(self.site_cli("portfolio", "--json"))["tickets"], [])
        self.key("y", "确认当前版本")
        self.key("\r", "待项目接单")
        self.key("\x1b[B", "项目现场")
        self.key("\x1b[17~", "可核对接单")
        review = self.key("a", "Y 确认接单")
        self.assertIn("研发工程师", review)
        self.assertIn("工具上限", review)
        self.press("y")
        self.expect("项目验收通过", 35)
        self.assertTrue(self.server.escalate, "a one-file check should go directly to the Worker")
        returned = self.key("\x1b", "交付报告")
        if "现场报告" not in returned:
            self.expect("现场报告", 20)
        self.key("\x1b[F", "Y 确认")
        self.key("y", "确认当前版本")
        self.key("\r", "3/3 步已完成")
        record = self.site_cli("team", "--json")
        self.assertEqual(json.loads(record)["runs"][0]["status"], "completed")
        self.assertNotIn(b"PRIVATE_SITE", record)
        self.assertNotIn("PRIVATE_SITE", json.dumps(self.requests[-1], ensure_ascii=False))

    def test_f6_rejects_a_changed_ticket_before_launch(self):
        self.setup_site()
        self.site_cli("dispatch", "gallery", "核对项目", "--accept", "file:README.md exists")
        ticket = json.loads(self.site_cli("portfolio", "--json"))["tickets"][0]
        self.open_authorized()
        self.key("\x1b[17~", "核对项目")
        self.key("a", "Y 确认接单")
        self.site_cli("cancel", ticket["id"])
        self.key("y", "已更新")
        self.assertFalse(self.requests)

    def test_cross_team_address_protects_drafts_and_task_owns_the_artifact_tab(self):
        self.create_team()
        self.key("r", "本次目标")
        self.key("\r", "任务已入队")
        self.expect("3/4 步已完成", 20)
        self.key("\x1bOP", "和管家聊聊")
        subprocess.check_output([*self.cli, "team", "new", "personal", "出行 助理组"],
                                cwd=self.root, env=self.env, stdin=subprocess.DEVNULL, timeout=15)
        self.key("\x1b[18~", "出行 助理组")
        self.key("\x1bOP", "和管家聊聊")
        self.key("\x1b[200~@出行 助理组/未知成员 SECRET\x1b[201~\r", "该团队没有这位成员")
        self.key("\x15\x1b[200~@出行 助理组/预算助理 /not-a-command\x1b[201~\r", "已收到管家消息")
        self.key("\x1b[200~BUDGET_DRAFT\x1b[201~", "BUDGET_DRAFT")
        self.key("\x1bOQ", "需求评审")
        self.key("\r", "汇总与验收")
        self.key("\x1bOR", "文稿")
        self.key("\x1bOP", "和管家聊聊")
        self.key("\x1b[200~@出行 助理组/预算助理\x1b[201~\r", "BUDGET_DRAFT")
        self.assertEqual(len(self.requests), 5)
        msg = json.dumps(self.requests[-1], ensure_ascii=False)
        self.assertNotIn("SECRET", msg)
        self.assertNotIn("需求评审", msg)
        self.assertIn("预算助理", msg)
        self.assertIn("/not-a-command", msg)

    def start_with_future_teams(self):
        self.quit()
        path = self.root / "agent" / "http-daemon" / "personal-pm" / "teams.json"
        data = b'{"version":500,"future":"preserve"}'
        path.write_bytes(data)
        path.chmod(0o600)
        self.start()
        return path, data

    def test_broken_teams_do_not_erase_the_pm_or_get_replaced(self):
        path, data = self.start_with_future_teams()
        self.key("\x1b[200~照常聊天\x1b[201~\r", "已收到管家消息")
        self.key("\x1b[18~", "产品研发组")
        self.key("\r", "创建产品研发组")
        self.key("\r", "未能保存")
        # A passive refresh must not replace the outcome of the user's action.
        time.sleep(1.1)
        self.size(31, 104)
        self.expect("未能保存", 4)
        self.quit()
        self.assertEqual(path.read_bytes(), data)
        self.assertEqual(len(self.requests), 1)
        self.assertNotIn("preserve", json.dumps(self.requests))

    def test_unreadable_teams_do_not_freeze_the_project_list(self):
        path, data = self.start_with_future_teams()
        self.setup_site()
        self.key("\x1bOQ", "进行中")
        self.site_cli("dispatch", "gallery", "独立项目更新", "--accept", "file:README.md exists")
        self.expect("独立项目更新", 5)
        self.assertEqual(self.tickets()[0]["state"], "queued")
        self.assertEqual(path.read_bytes(), data)
        self.assertFalse(self.requests)

    def test_teaching_and_direct_assignment_stay_out_of_private_chat(self):
        self.create_team()
        self.key("\x1b[15~", "T 带教")
        self.key("\x1b[B", "产品经理")
        self.key("t", "示范你希望的写法")
        self.key("\x1b[200~请补充测试标准\x1b[201~\r", "包含适用条件")
        # Command and Enter are separate keystrokes. A terminal deliberately
        # treats an unframed multiline burst as pasted content.
        self.key("/adopt", "Enter 执行")
        self.key("\r", "采用成员带教建议")
        self.key("\r", "成员能力已更新")
        self.key("\x1bOP", "和管家聊聊")
        self.key("\x1b[200~请团队分析这个问题\x1b[201~\r", "可单人完成")
        self.key("/launch", "Enter 执行")
        self.key("\r", "单次委派")
        self.key("\x13", "任务已入队")
        self.expect("待你确认")
        self.key("\r", "已收到管家消息")
        self.key("\r", "Y 确认")
        self.key("y", "确认当前版本")
        self.key("\r", "1/1 步已完成")
        self.key("\x1bOR", "文稿")
        self.key("c", "用产物继续")
        self.key("\r", "2 / 2")
        self.key("\x1b[200~写成短讯\x1b[201~\x13", "任务已入队")
        self.expect("待你确认")
        self.key("i", "引用 · 直接委派")
        self.quit()
        saved = json.loads(subprocess.check_output([*self.cli, "team", "--json"], cwd=self.root,
                                                   env=self.env, timeout=15, stdin=subprocess.DEVNULL))
        self.assertEqual(saved["teams"][0]["roles"][0]["knowledge"][0]["name"], "交付规则")
        self.assertEqual(saved["runs"][0]["flow"]["steps"][0]["role"], "product")
        self.assertEqual(saved["runs"][0]["goal"], "独立分析")
        self.assertEqual(len(self.requests), 4)
        self.assertEqual(saved["runs"][1]["source"]["run"], saved["runs"][0]["id"])
        self.assertIn("已收到管家消息", json.dumps(self.requests[3], ensure_ascii=False))
        self.assertNotIn("包含适用条件", json.dumps(self.requests[1], ensure_ascii=False))
        self.assertIn("包含适用条件", json.dumps(self.requests[2], ensure_ascii=False))

    def test_pmp_steps_use_distinct_chats_and_link_live_duties(self):
        self.key("/pmp skills", "Enter 执行")
        self.key("\r", "pmp-flow-control")
        self.key("\x1b[18~", "产品研发组")
        self.key("p", "按交付组队")
        self.key("\x1b[200~发布团队 MASTER_GOAL\x1b[201~\r", "标出用户变化")
        self.key("/adopt", "Enter 执行")
        self.key("\r", "保存 PMP 分工")
        self.key("\r", "按交付分工")
        self.key("\r", "更新公告")
        self.key("s", "Sub-PM 分工")
        self.key("\x1b[200~查证来源\x1b[201~\r", "注明出处")
        self.key("/adopt", "Enter 执行")
        self.key("\r", "保存 PMP 分工")
        self.key("\r", "按交付分工")
        self.assertEqual(len(self.requests), 2)
        self.assertIn("pmp-work-packages", json.dumps(self.requests[0]))
        self.assertIn("pmp-change-control", json.dumps(self.requests[1]))
        self.assertNotIn("MASTER_GOAL", json.dumps(self.requests[1]))
        self.key("r", "本次目标")
        self.key("\r", "任务已入队")
        self.expect("3/4 步已完成", 20)
        self.key("\x1bOQ", "进行中")
        self.key("b", "等你验收")
        self.key("\r", "Y 确认")
        detail = self.key("\r", "兼容报告 · 提供版本号")
        self.assertIn("验收清单", detail)
        self.assertIn("更新公告 · 标出用户变化", detail)
        self.assertNotIn("引用表 · 注明出处", detail)
        self.key("\x1b", "Y 确认")
        self.key("s", "当前交接")
        self.key("\x1b[200~谁来确认？\x1b[201~\r", "汇总已就绪")
        self.key("\x1b", "Y 确认")
        self.key("y", "确认当前版本")
        self.key("\r", "4/4 步已完成")
        self.key("/owners", "Enter 执行")
        self.key("\r", "目前没有未完成")
        self.assertEqual(len(self.requests), 7)

    def test_refine_explicitly_links_the_latest_planning_turn(self):
        self.key("/pmp MASTER_GOAL", "Enter 执行")
        self.key("\r", "标出用户变化")
        self.key("/refine CHANGE_TO_ONE", "Enter 执行")
        self.key("\r", "只保留编辑")
        self.assertEqual(len(self.requests), 2)
        second = json.dumps(self.requests[1], ensure_ascii=False)
        self.assertIn("CHANGE_TO_ONE", second)
        self.assertIn("MASTER_GOAL", second)
        self.assertIn("提供版本号", second)
        self.key("/adopt", "Enter 执行")
        review = self.key("\r", "确认操作")
        self.assertIn("1 位成员", review)
        self.key("\r", "按交付分工")
        self.assertEqual(len(self.requests), 2)

    def test_pmp_manual_team_needs_no_model_and_plain_people_are_editable(self):
        self.key("/flat", "Enter 执行")
        self.key("\r", "手动分工")
        self.key("\x1b[200~校对组\x1b[201~\r", "2 / 4")
        self.key("\x1b[200~检查稿件\x1b[201~\r", "3 / 4")
        self.key("\x1b[200~编辑 | 标题 | 不超过十字\n读者｜试读｜指出歧义\x1b[201~\r", "4 / 4")
        self.key("\x1b[200~读者\x1b[201~\r", "按交付分工")
        self.key("\r", "合并交付")
        self.key("\x1b[15~", "编辑")
        state = json.loads(subprocess.check_output([*self.cli, "team", "--json"], cwd=self.root,
                                                  env=self.env, timeout=15, stdin=subprocess.DEVNULL))
        team = state["teams"][0]
        self.assertEqual(team["roles"][1]["id"], team["flows"][0]["steps"][-1]["role"])
        self.assertEqual(state["runs"], [])
        self.assertFalse(self.requests)

    def test_flow_editor_and_draft_switch_on_a_small_terminal(self):
        self.create_team()
        self.key("n", "新建流程")
        self.key("\x1b[200~校对清单\x1b[201~\r", "校对清单")
        self.key("\x1b[200~核对目标\x1b[201~\r", "3 / 3")
        self.key("\r", "添加步骤")
        self.key("\x1b[200~审阅\x1b[201~\r", "审阅")
        self.key("\x1b[C\r", "交互设计师")
        self.key("\x1b[200~检查边界条件\x1b[201~\x13", "已保存")
        self.size(16, 48)
        detail = self.key("\r", "任务说明")
        self.assertIn("交互设计师", detail)
        self.assertIn("检查边界条件", detail)
        self.key("\x1b", "Enter 详情")
        self.key("\x1bOP", "私人管家")
        self.key("\x1b[200~草稿不应串线\x1b[201~", "草稿不应串线")
        self.key("\x1b[15~", "团队助理")
        other = self.key("\r", "我会推荐")
        self.assertNotIn("草稿不应串线", other)
        self.key("\x1bOP", "草稿不应串线")
        self.quit()
        saved = json.loads(subprocess.check_output([*self.cli, "team", "--json"], cwd=self.root,
                                                   env=self.env, timeout=15, stdin=subprocess.DEVNULL))
        flow = saved["teams"][0]["flows"][1]
        self.assertEqual(flow["name"], "校对清单")
        self.assertEqual(flow["steps"][0]["role"], "design")
        self.assertEqual(flow["steps"][0]["instruction"], "检查边界条件")
        self.assertFalse(self.requests)

    def test_personal_desk_is_native_and_review_survives_navigation(self):
        self.key("\x1b[18~", "产品研发组")
        self.key("\r", "创建产品研发组")
        self.key("\r", "需求评审")
        self.key("r", "本次目标")
        self.press("\x15")
        self.key("\x1b[200~WEEKEND 功能规划\x1b[201~", "WEEKEND")
        self.key("\r", "任务已入队")
        self.expect("3/4 步已完成")
        self.key("\x1b[F", "Y 确认")
        self.key("y", "确认当前版本")
        self.key("\r", "4/4 步已完成")
        self.key("\x1bOR", "文稿")
        self.key("\r", "终端确认稿")
        self.key("\x1bOP", "和管家聊聊")
        self.key("\x1b[200~测试管家消息\x1b[201~", "测试管家消息")
        answer = self.key("\r", "已收到管家消息")
        # Wait for the idle frame before changing sections.
        if "Enter 发送" not in answer.split("已收到管家消息")[-1]:
            self.expect("Enter 发送")
        self.size(15, 47)
        self.key("\x1bOQ", "进行中")
        self.key("\r", "已完成")
        self.key("\x03", "再按一次 Ctrl+C 退出")
        self.quit("\x03")
        saved = json.loads(subprocess.check_output([*self.cli, "team", "--json"], cwd=self.root,
                                                   env=self.env, timeout=15, stdin=subprocess.DEVNULL))
        self.assertEqual(saved["runs"][0]["status"], "completed")
        self.assertEqual(len(self.requests), 5)
        self.assertTrue(all(not r.get("tools") for r in self.requests[:4]))
        self.assertNotIn("终端确认稿", json.dumps(self.requests[-1], ensure_ascii=False))


if __name__ == "__main__":
    unittest.main()

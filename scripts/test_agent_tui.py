#!/usr/bin/env python3
"""Exercise Kiana Agent on a real PTY and a loopback-only streaming model."""
from __future__ import annotations

import base64
import json
import os
import pty
import re
import select
import subprocess
import threading
import time
import unittest
from http.server import BaseHTTPRequestHandler

import test_work_team_tui as work


def current_turn(messages):
    """Return the human prompt and its tool results, excluding earlier turns."""
    # Agent reminders also use role=user (plan_reminder.rs::is_synthetic_note).
    notes = ("<system-reminder>", "<plan-reminder", "<plan-state ", "<pm-home", "<skill-directory-update")
    results = []
    for message in reversed(messages):
        if message["role"] == "tool":
            results.append(message)
        elif message["role"] == "user":
            prompt = message["content"]
            if not isinstance(prompt, str):
                prompt = "".join(block.get("text", "") for block in prompt)
            if not prompt.lstrip().startswith(notes):
                return prompt, results[::-1]
    raise AssertionError("Missing user prompt in terminal request")


class Model(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["content-length"])))
        self.server.requests.append(request)
        messages = request["messages"]
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        prompt = json.dumps([m for m in messages if m.get("role") == "user"], ensure_ascii=False)
        tools = [m for m in messages if m.get("role") == "tool"]
        try:
            if "CHECK_EDIT" in prompt and not tools:
                self.tool("read", dict(path="dialog.txt"), call_id="read-dialog")
            elif (("CHECK_EDIT" in prompt and len(tools) == 1)
                  or ("UNREAD_EDIT" in prompt and not tools)):
                self.tool("edit", dict(path="dialog.txt", edits=[
                    dict(oldText="请输入密码继续\n", newText="请输入账号继续\n")
                ]))
            elif tools:
                self.chunk({"content": "已收到工具结果"}, "stop")
            elif "SHOW_TOOL" in prompt:
                self.tool("read", dict(path="README.md"))
            elif "DELAY_WRITE" in prompt:
                self.chunk({"content": "正在核对写入"})
                self.server.release.wait(timeout=20)
                self.tool("write", dict(path="delayed.txt", content="MUST_NOT_BE_WRITTEN"))
            elif "CHECK_WRITE" in prompt:
                self.tool("write", dict(path="approval.txt", content="APPROVAL_SENTINEL"))
            elif "CHECK_COMMAND" in prompt:
                self.tool("bash", dict(command="printf 'COMMAND_SENTINEL'"))
            elif "SLOW_TURN" in prompt:
                self.chunk({"content": "正在等待第二段"})
                self.server.release.wait(timeout=12)
                self.chunk({"content": "第二段到达"}, "stop")
            else:
                self.chunk({"content": "### 本地回复\n\n- 已看到你的请求\n"})
                self.chunk({"content": "```diff\n+确认完成\n```\n\x1b]52;c;FAKE\x07"}, "stop")
            self.wfile.write(b"data: [DONE]\n\n")
        except (BrokenPipeError, ConnectionResetError):
            pass

    def tool(self, name, args, *, call_id="test-tool"):
        self.chunk({"tool_calls": [dict(index=0, id=call_id, type="function",
                                         function=dict(name=name, arguments=json.dumps(args))) ]}, "tool_calls")

    def chunk(self, delta, finish=None):
        chunk = dict(id="terminal", model="local-test", created=0, object="chat.completion.chunk",
                     choices=[dict(index=0, delta={"role": "assistant", **delta}, finish_reason=finish)],
                     usage=dict(prompt_tokens=11, completion_tokens=2, total_tokens=13))
        self.wfile.write(("data: " + json.dumps(chunk) + "\n\n").encode())
        self.wfile.flush()


class Terminal(unittest.TestCase):
    setUp = work.Desk.setUp
    size = work.Desk.size
    press = work.Desk.press
    terminate = work.Desk.terminate
    args = ["--app", "agent"]
    env_changes = {}
    configured = True
    screen_mode = None
    planning = None
    width = 100
    height = 29

    def start(self):
        self.server.RequestHandlerClass = Model
        self.server.release = threading.Event()
        self.addCleanup(self.server.release.set)
        self.project = self.root / "kiana-project"
        self.project.mkdir()
        (self.project / "README.md").write_text("LOCAL_READ_RESULT\n")
        self.env.update(self.env_changes)
        # An installed external terminal must never be invoked implicitly.
        client = self.root / "external"
        client.write_text('#!/bin/sh\ntouch "$HOME/external-started"\nexit 42\n')
        client.chmod(0o700)
        self.env["KIANA_CODEX_BIN"] = str(client)
        if self.screen_mode or self.planning:
            settings = self.root / "agent" / "settings.json"
            config = json.loads(settings.read_text())
            if self.screen_mode:
                config["tuiMode"] = self.screen_mode
            if self.planning:
                config["planning"] = self.planning
            settings.write_text(json.dumps(config))
        path = self.root / "agent" / "models.json"
        if not self.configured:
            path.unlink()
        else:
            conf = json.loads(path.read_text())
            models = conf["providers"]["fixture"]["models"]
            models.append({**models[0], "id": "local-second", "name": "Second"})
            path.write_text(json.dumps(conf))
        self.launch_agent()

    def launch_agent(self):
        self.master, slave = pty.openpty()
        self.addCleanup(os.close, self.master)
        self.size(self.height, self.width)
        self.proc = subprocess.Popen([*self.cli[:2], *self.args], env=self.env, cwd=self.project,
                                     stdin=slave, stdout=slave, stderr=slave, start_new_session=True)
        os.close(slave)
        self.addCleanup(self.terminate)
        self.output = b""
        self.expect_startup()

    def expect_startup(self):
        self.expect("Kiana Work" if "work" in self.args else "Kiana Agent")
        self.assertFalse((self.root / "external-started").exists())

    def expect(self, needle, timeout=12):
        limit = time.monotonic() + timeout
        data = b""
        while time.monotonic() < limit and self.proc.poll() is None:
            if not select.select([self.master], [], [], 0.1)[0]:
                continue
            try:
                part = os.read(self.master, 65536)
            except OSError:
                break
            self.output += part
            data += part
            if not work.complete_paint(data):
                continue
            view = re.sub(r"\x1b\[[?0-9;>]*[A-Za-z~]", "", data.decode(errors="replace"))
            if needle in view:
                return view
        self.fail(f"Missing {needle!r} with exit {self.proc.poll()}. {data[-1000:]!r}")

    def key(self, key, needle):
        self.press(key)
        return self.expect(needle)

    def approve(self, key, needle):
        # Approval shortcuts only select after a short appearance cooldown;
        # confirming is a separate Enter press.
        time.sleep(0.45)
        self.press(key)
        time.sleep(0.05)
        return self.key("\r", needle)

    def confirm(self, needle):
        time.sleep(0.45)
        return self.key("\r", needle)

    def send(self, text, needle):
        return self.key("\x1b[200~" + text + "\x1b[201~\r", needle)

    def quit(self, exit_key="\x04"):
        self.press(exit_key)
        code, frames = work.wait_for_pty_exit(self.proc, self.master, 8)
        self.output += frames
        self.assertEqual(code, 0)
        self.assertFalse((self.root / "external-started").exists())
        self.assertNotIn(b"test-key", self.output)
        self.assertNotIn(b"codex", self.output.lower())

class Agent(Terminal):
    def test_empty_ctrl_c_requires_two_consecutive_presses_within_two_seconds(self):
        hint = "再按一次 Ctrl+C 退出"
        self.key("编辑中", "编辑中")
        self.assertNotIn(hint, self.key("\x03", "描述任务"))
        self.key("\x03", hint)
        self.key("继续输入", "继续输入")
        self.key("\x03", "描述任务")
        self.key("\x03", hint)
        time.sleep(2.1)
        self.key("\x03", hint)
        self.quit("\x03")


    def test_agent_sends_multiline_text_and_displays_safe_markdown(self):
        self.assertFalse(self.requests)
        self.key("检查项目", "检查项目")
        self.key("\x0a", "检查项目")
        self.key("以及文档", "以及文档")
        answer = self.key("\r", "确认完成")
        self.assertIn("本地回复", answer)
        self.assertNotIn(b"\x1b]52;c;FAKE", self.output)
        self.assertEqual(len(self.requests), 1)
        self.assertIn("检查项目\\n以及文档", json.dumps(self.requests[0], ensure_ascii=False))
        self.key("\x1b[A", "以及文档")
        self.key("\x1b[B", "描述任务")
        self.quit()

    def test_long_paste_does_not_submit_the_earlier_prompt(self):
        self.key("保留原文", "保留原文")
        self.key("\x1b[200~" + "x" * 65536 + "\x1b[201~\r", "超过 64 KiB")
        self.key("补充", "保留原文补充")
        self.assertFalse(self.requests)
        self.key("\r", "确认完成")
        self.assertEqual(len(self.requests), 1)
        self.assertIn("保留原文补充", json.dumps(self.requests[0], ensure_ascii=False))
        self.quit()

    def test_vertical_arrows_edit_multiline_draft(self):
        self.key("\x1b[200~确认\n范围\x1b[201~", "范围")
        self.press("\x1b[A")
        self.key("时间", "确认时间")
        self.key("\r", "确认完成")
        self.assertIn("确认时间\\n范围", json.dumps(self.requests[0], ensure_ascii=False))
        self.quit()

    def test_status_distinguishes_projection_and_next_request(self):
        view = self.send("/status", "会话编号")
        self.assertIn("项目配置", view)
        self.assertIn("~/kiana-project", view)
        self.assertIn("工具定义", self.send("/context", "下次请求估算"))
        self.assertFalse(self.requests)
        self.quit()

    def test_quit_during_plan_approval(self):
        self.send("/plan edit", "编辑计划")
        self.key("先跑测试", "先跑测试")
        self.key("\x13", "计划已保存")
        self.send("/plan approve", "批准当前版本")
        self.quit()
        self.assertFalse(self.requests)

    def test_keyboard_palette_preserves_draft_model_and_plan_state(self):
        self.key("保留草稿", "保留草稿")
        self.key("\x10", "/model")
        self.key("对话模型", "选择对话模型")
        self.key("\r", "local-second")
        self.key("second", "local-second")
        self.key("\r", "切换模型报价")
        self.key("\r", "已切换至")
        self.assertNotIn("test-key", self.output.decode(errors="replace"))
        self.key("\x15", "描述任务")
        self.send("/plan", "计划模式已开启")
        self.send("/plan off", "已退出计划模式")
        self.send("/rename 终端测试", "终端测试")
        self.key("/unknown", "没有匹配项")
        self.key("\r", "未知命令")
        self.assertFalse(self.requests)
        self.send("使用新模型", "确认完成")
        self.assertEqual(self.requests[0]["model"], "local-second")
        self.quit()

    def test_running_stream_can_be_interrupted_before_final_delta(self):
        self.send("SLOW_TURN", "正在等待第二段")
        self.key("\x1b", "本轮已停止")
        self.assertNotIn("第二段到达".encode(), self.output)
        self.server.release.set()
        self.quit()

    def test_files_and_history_do_not_send_early(self):
        docs = self.project / "docs"
        docs.mkdir()
        referenced = docs / "项目 说明.md"
        referenced.write_text("BEFORE_SEND_BODY")
        (docs / "不相关.md").write_text("UNRELATED_PRIVATE_BODY")
        self.key("请检查 @do", "项目 说明.md")
        self.key("\x14", "docs/")
        self.key("\r", "项目 说明.md")
        self.key("项目", "项目 说明.md")
        self.key("\r", '@"docs/项目 说明.md"')
        self.assertFalse(self.requests)
        self.assertNotIn(b"BEFORE_SEND_BODY", self.output)
        self.assertNotIn(b"UNRELATED_PRIVATE_BODY", self.output)
        referenced.write_text("PRIVATE_FILE_BODY")
        self.key("\r", "确认完成")
        self.assertEqual(len(self.requests), 1)
        users = [message for message in self.requests[-1]["messages"]
                 if message["role"] == "user"]
        request = json.dumps(users[-1], ensure_ascii=False)
        self.assertIn("docs/项目 说明.md", request)
        self.assertIn("PRIVATE_FILE_BODY", request)
        whole_request = json.dumps(self.requests[-1], ensure_ascii=False)
        self.assertNotIn("BEFORE_SEND_BODY", whole_request)
        self.assertNotIn("UNRELATED_PRIVATE_BODY", whole_request)
        self.key("第二个问题", "第二个问题")
        self.key("\x12", "输入历史")
        self.key("项目", "项目 说明.md")
        self.key("\r", "项目 说明.md")
        self.key("\x1b[B", "第二个问题")
        self.key("\x15", "描述任务")
        self.quit()

    def test_plan_editor_approval_and_cancel_stay_local(self):
        self.send("/plan edit", "编辑计划")
        self.key("核对接口", "核对接口")
        self.key("\r", "编辑计划")
        self.key("运行测试", "运行测试")
        self.key("\x13", "计划已保存")
        status = self.send("/plan status", "计划模式 · 规划中")
        revision = re.search(r"规划中 +v(\d+)", status)
        self.assertIsNotNone(revision)
        first = self.send("/plan approve", "批准当前版本")
        self.assertIn("计划审批  v" + revision[1], first)
        self.assertIn("核对接口", first)
        self.assertIn("运行测试", first)
        self.key("\x1b", "已保留计划模式")
        self.send("/plan edit", "编辑计划")
        self.key("更新版本", "更新版本")
        self.key("\x13", "计划已保存")
        self.send("/plan approve", "批准当前版本")
        self.key("\x1b[B", "批准当前版本")
        self.key("\r", "计划已批准")
        self.assertFalse(self.requests)
        self.quit()

    def test_quit_after_cancelling_plan_editor_and_while_waiting(self):
        self.send("/plan edit", "编辑计划")
        self.key("临时内容", "临时内容")
        self.key("\x1b", "已放弃本次修改")
        self.send("/plan edit", "编辑计划")
        self.key("正式计划", "正式计划")
        self.key("\x13", "计划已保存")
        prompt = self.send("/plan approve", "批准当前版本")
        self.assertNotIn("临时内容", prompt)
        self.assertFalse(self.requests)
        self.key("\x03", "已保留计划模式")
        self.quit()

    def test_tool_preview_is_collapsed_until_expanded(self):
        self.send("SHOW_TOOL", "已收到工具结果")
        self.assertNotIn(b"LOCAL_READ_RESULT", self.output)
        self.key("\x0f", "LOCAL_READ_RESULT")
        self.key("\x0f", "已折叠工具输出")
        self.assertEqual(len(self.requests), 2)
        self.quit()


class Decisions(Terminal):
    args = ["--app", "agent", "--permission-mode", "default"]

    def test_write_cancel_leaves_project_untouched(self):
        self.send("CHECK_WRITE", "APPROVAL_SENTINEL")
        self.confirm("本轮已停止")
        self.assertEqual(len(self.requests), 1)
        self.assertFalse((self.project / "approval.txt").exists())
        self.quit()

    def test_write_allow_once_uses_the_matching_request(self):
        self.send("CHECK_WRITE", "APPROVAL_SENTINEL")
        self.approve("1", "已收到工具结果")
        self.assertEqual((self.project / "approval.txt").read_text(), "APPROVAL_SENTINEL")
        self.quit()

    def test_small_window_cannot_approve_hidden_write(self):
        self.send("CHECK_WRITE", "APPROVAL_SENTINEL")
        self.key("\x1b[A", "仅允许这一次")
        self.size(7, 22)
        self.expect("放大终端")
        self.press("\r")
        time.sleep(0.2)
        self.assertFalse((self.project / "approval.txt").exists())
        self.assertEqual(len(self.requests), 1)
        self.size(29, 100)
        self.expect("APPROVAL_SENTINEL")
        self.confirm("本轮已停止")
        self.assertEqual(len(self.requests), 1)
        self.assertFalse((self.project / "approval.txt").exists())
        self.quit()

    def test_unread_edit_returns_to_the_model_without_asking_for_approval(self):
        path = self.project / "dialog.txt"
        content = "请输入密码继续\n"
        path.write_text(content)
        self.send("UNREAD_EDIT", "已收到工具结果")
        self.assertEqual(len(self.requests), 2)
        _, results = current_turn(self.requests[1]["messages"])
        self.assertEqual(len(results), 1)
        self.assertIn("请先用 read", results[0]["content"])
        self.assertNotIn("请求修改文件".encode(), self.output)
        self.assertEqual(path.read_text(), content)
        self.quit()

    def test_command_shows_full_preview_and_can_be_declined(self):
        self.send("CHECK_COMMAND", "请求运行命令")
        self.assertIn("运行命令前确认".encode(), self.output)
        self.assertIn(b"COMMAND_SENTINEL", self.output)
        self.assertIn(str(self.project).encode(), self.output)
        self.key("\x1b", "本轮已停止")
        self.assertEqual(len(self.requests), 1)
        self.quit()


class EditReview(Terminal):
    args = Decisions.args
    env_changes = {"FORCE_COLOR": "3"}

    def test_cjk_edit_preview_is_complete_and_denied_by_default(self):
        path = self.project / "dialog.txt"
        content = "上一行\n请输入密码继续\n下一行\n"
        path.write_text(content)
        view = self.send("CHECK_EDIT", "请输入账号继续")
        self.assertEqual(len(self.requests), 2)
        _, results = current_turn(self.requests[1]["messages"])
        self.assertEqual(len(results), 1)
        self.assertEqual(results[0]["tool_call_id"], "read-dialog")
        self.assertIn("请输入密码继续", results[0]["content"])
        self.assertIn("请求修改文件", view)
        self.assertIn("› 3 拒绝并说明原因", view)
        self.assertIn("│ 1 1   上一行", view)
        self.assertIn("│ 2   - 请输入密码继续", view)
        self.assertIn("│   2 + 请输入账号继续", view)
        self.assertIn("│ 3 3   下一行", view)
        if self.env_changes.get("NO_COLOR"):
            self.assertNotIn(b"\x1b[7m", self.output)
            for word in ["密码", "账号"]:
                self.assertIn(f"请输入\x1b[4m{word}\x1b[24m继续".encode(), self.output)
        else:
            for word in ["密码", "账号"]:
                self.assertIn(f"请输入\x1b[7m{word}\x1b[27m继续".encode(), self.output)
        self.confirm("本轮已停止")
        self.assertEqual(len(self.requests), 2)
        self.assertEqual(path.read_text(), content)
        self.quit()


class PlainEditReview(EditReview):
    env_changes = {"NO_COLOR": "1"}


class PlanOptions(Terminal):
    planning = {"planMode": "approval", "approval": {"defaultChoice": "accept_auto"}}

    def test_auto_edits_require_confirmation_and_respect_explicit_preselection(self):
        self.send("/plan edit", "编辑计划")
        self.key("核对项目说明", "核对项目说明")
        self.key("\x13", "计划已保存")
        choices = self.send("/plan approve", "批准并自动接受编辑")
        self.assertIn("› 批准并自动接受编辑", choices)
        self.key("\x1b", "已保留计划模式")
        self.send("/plan approve", "› 批准并自动接受编辑")
        self.key("\r", "计划已批准。当前权限 · ~ 改文件不问")
        self.assertFalse(self.requests)
        self.quit()


class StrictPlan(Terminal):
    planning = {"planMode": "strict", "approval": {"defaultChoice": "accept_auto"}}

    def test_strict_overrides_the_preset_and_omits_auto_edits(self):
        self.send("/plan edit", "编辑计划")
        self.key("严格计划", "严格计划")
        self.key("\x13", "计划已保存")
        choices = self.send("/plan approve", "批准当前版本")
        self.assertIn("严格模式", choices)
        self.assertIn("› 继续规划", choices)
        self.assertNotIn("批准并自动接受编辑", choices)
        self.key("\r", "已保留计划模式")
        self.assertFalse(self.requests)
        self.quit()


class ProjectTrust(Terminal):
    def launch_agent(self):
        (self.project / "AGENTS.md").write_text("STARTUP_TRUST_SENTINEL\n")
        super().launch_agent()

    def expect_startup(self):
        menu = self.expect("信任这个文件夹")
        self.assertIn("仅本次信任", menu)
        self.assertIn("不信任", menu)
        self.assertIn("更多", menu)
        self.assertNotIn("信任父文件夹", menu)
        self.assertNotIn("仅本次不信任", menu)

    def test_session_only_choice_loads_local_project_without_persisting_trust(self):
        self.press("\x1b[B\r")
        self.expect("Kiana Agent")
        self.send("核对项目指令", "确认完成")
        self.assertIn("STARTUP_TRUST_SENTINEL", json.dumps(self.requests[0]))
        self.assertFalse((self.root / "agent" / "trust.json").exists())
        self.quit()

    def test_more_offers_parent_and_temporary_denial(self):
        self.press("\x1b[B" * 3 + "\r")
        menu = self.expect("仅本次不信任")
        self.assertIn("信任父文件夹", menu)
        self.press("\x1b[B\r")
        self.expect("Kiana Agent")
        self.send("核对项目指令", "确认完成")
        self.assertNotIn("STARTUP_TRUST_SENTINEL", json.dumps(self.requests[0]))
        self.assertFalse((self.root / "agent" / "trust.json").exists())
        self.quit()


class LocalResources(Terminal):
    def start(self):
        skill = self.root / "agent" / "skills" / "test-checklist"
        skill.mkdir(parents=True)
        (skill / "SKILL.md").write_text(
            "---\nname: test-checklist\ndescription: Check a local release checklist\n---\n\nCHECKLIST_FIXTURE\n"
        )
        super().start()

    def test_skills_use_the_session_catalog_and_wait_for_submission(self):
        self.send("/skills", "/skill:test-checklist")
        self.key("\r", "Enter 执行命令")
        self.assertFalse(self.requests)
        self.key("测试检查项", "测试检查项")
        self.key("\r", "确认完成")
        self.assertEqual(len(self.requests), 1)
        self.assertIn("测试检查项", json.dumps(self.requests[0], ensure_ascii=False))
        self.assertIn("CHECKLIST_FIXTURE", json.dumps(self.requests[0]))
        self.quit()


class ExtensionTerminal(Terminal):
    def start(self):
        script = self.root / "messages.js"
        script.write_text("""
export default function(kiana) {
    kiana.on("session_start", async (_, ctx) => ctx.ui.setStatus("build", "START_LOCAL"));
    kiana.registerCommand("tui-note", {
        description: "Publish a local status update",
        handler: async (args, ctx) => {
            ctx.ui.setStatus("build", "STATUS_LOCAL");
            ctx.ui.setWidget("step", ["WIDGET_LOCAL", "SECOND_LINE"]);
            ctx.ui.notify("NOTICE_LOCAL " + args, "warning");
        },
    });
}
""")
        self.args = ["--app", "agent", "-e", str(script)]
        super().start()


class ExtensionNotices(ExtensionTerminal):
    def test_extension_ui_updates_stay_in_the_foreground(self):
        self.assertIn(b"START_LOCAL", self.output)
        note = self.send("/tui-note", "NOTICE_LOCAL")
        self.assertIn("扩展提醒", note)
        self.assertIn("STATUS_LOCAL", note)
        status = self.send("/status", "SECOND_LINE")
        self.assertIn("WIDGET_LOCAL", status)
        self.assertNotIn("START_LOCAL", status)
        self.assertIn("STATUS_LOCAL", status)
        self.assertFalse(self.requests)
        self.send("继续聊天", "确认完成")
        self.assertEqual(len(self.requests), 1)
        for marker in ["START_LOCAL", "NOTICE_LOCAL", "WIDGET_LOCAL", "STATUS_LOCAL"]:
            self.assertNotIn(marker, json.dumps(self.requests[0]["messages"]))
        self.quit()


class OfflineExtension(ExtensionTerminal):
    configured = False

    def test_local_command_works_without_model_and_leaves_images_queued(self):
        self.assertIn("未选择模型".encode(), self.output)
        (self.project / "pixel.png").write_bytes(base64.b64decode(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg=="
        ))
        self.send("/attach pixel.png", "已添加")
        self.send("/tui-note\nARGUMENT", "NOTICE_LOCAL ARGUMENT")
        status = self.send("/status", "SECOND_LINE")
        self.assertIn("图片 1 · 1 KB   /detach 移除", status)
        self.send("/detach", "已移除待发送的图片")
        self.assertFalse(self.requests)
        self.quit()


class ExternalClient(Terminal):
    env_changes = {"KIANA_TERMINAL_CLIENT": "external"}

    def expect_startup(self):
        self.assertEqual(self.proc.wait(timeout=15), 42)

    def test_explicit_opt_in_launches_the_compatibility_client(self):
        self.assertTrue((self.root / "external-started").exists())
        self.assertFalse(self.requests)


class NativeDesk(Terminal):
    args = ["work"]
    env_changes = {"KIANA_TERMINAL_CLIENT": "external"}

    def test_team_desk_always_uses_the_native_terminal(self):
        self.key("\x1b[19~", "输入搜索")
        self.key("\x1b", "和管家聊聊")
        self.assertFalse(self.requests)
        self.quit()


class NativeEntry(Terminal):
    args = []
    env_changes = {"NO_COLOR": "1"}
    width = 43
    height = 14

    def test_plain_small_screen_resize_and_no_external_client(self):
        self.assertIn(b"\x1b[?1049h", self.output)
        self.key("第一行", "第一行")
        self.key("\x1b[13;2u", "第一行")
        self.key("第二行", "第二行")
        self.size(28, 98)
        self.key("。", "第二行。")
        self.assertFalse(self.requests)
        self.assertNotRegex(self.output, rb"\x1b\[[0-9;]*m")
        self.key("\r", "确认完成")
        self.assertEqual(len(self.requests), 1)
        self.quit()


class ConfiguredFullscreen(Terminal):
    screen_mode = "fullscreen"

    def test_configured_fullscreen(self):
        self.assertIn(b"\x1b[?1049h", self.output)
        self.quit()


class Inline(Terminal):
    screen_mode = "fullscreen"
    args = ["--app", "agent", "--tui-mode", "regular", "START_ONCE"]

    def test_initial_prompt_and_regular_screen(self):
        if "确认完成".encode() not in self.output:
            self.expect("确认完成")
        self.assertNotIn(b"\x1b[?1049h", self.output)
        self.assertEqual(len(self.requests), 1)
        self.assertIn("START_ONCE", json.dumps(self.requests[0]["messages"]))
        self.quit()


class Offline(Terminal):
    configured = False

    def test_unconfigured_prompts_are_preserved_and_status_works(self):
        self.assertIn("未选择模型".encode(), self.output)
        self.send("等我选好模型", "尚未选择对话模型")
        self.key("\x10", "/model")
        self.key("\r", "尚无可用模型")
        self.key("\x1b", "等我选好模型")
        self.key("\x15", "描述任务")
        self.send(":runtime", "Model: unselected")
        self.assertFalse(self.requests)
        self.quit()


class WorkHome(Terminal):
    args = ["work"]

    def test_home_uses_fullscreen_when_no_override(self):
        self.assertIn(b"\x1b[?1049h", self.output)
        self.assertIn("私人管家".encode(), self.output)
        self.quit()


class FocusedWork(Terminal):
    args = ["work"]

    def local_work(self, command):
        result = subprocess.run([*self.cli, "-p", command], cwd=self.root, env=self.env,
                                input="", text=True, capture_output=True, timeout=20)
        self.assertEqual(result.returncode, 0, result.stderr)
        return result.stdout

    def start(self):
        self.local_work("/work create 保留这项事务")
        super().start()

    def test_explicit_home_enters_team_desk_in_the_same_process(self):
        self.assertIn("/work home".encode(), self.output)
        self.key("\x1b[9;5u", "Kiana Agent")
        self.key("\x1b[9;5u", "Kiana Work")
        self.send("/work list", "保留这项事务")
        self.assertFalse(self.requests)
        self.send("/work home", "和管家聊聊")
        self.key("\x1b[18~", "产品研发组")
        self.key("\x1bOP", "和管家聊聊")
        self.assertFalse(self.requests)
        self.send("回到管家后再问一个问题", "确认完成")
        self.assertEqual(len(self.requests), 1)
        self.quit()
        saved = self.local_work("/work list")
        self.assertIn("保留这项事务", saved)
        self.assertNotIn("(active)", saved)


class WorkRegular(Terminal):
    args = ["work"]
    screen_mode = "regular"

    def test_work_respects_regular_setting(self):
        self.assertNotIn(b"\x1b[?1049h", self.output)
        self.key("\x1bk", "跳到等你处理的第一件事")
        self.key("\x1b", "和管家聊聊")
        self.quit()


class Project(Terminal):
    args = ["--app", "work"]

    def test_project_pm_opens_in_its_own_directory(self):
        self.assertIn(b"\x1b[?1049h", self.output)
        view = self.send("/work list", "还没有工作记录")
        self.assertIn("Project PM", view)
        self.assertIn("kiana-project", view)
        self.assertFalse(self.requests)
        self.quit()


class Classic(Terminal):
    args = ["work", "--classic"]

    def test_work_session_commands_stay_local(self):
        self.send(":work home", "Home")
        self.send(":work list", "还没有工作记录")
        self.key("/", "/work")
        self.key("\x1b", "告诉管家")
        self.assertFalse(self.requests)
        self.quit()


class StopProjectionModel(Model):
    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["content-length"])))
        self.server.requests.append(request)
        messages = request["messages"]
        users = json.dumps([m for m in messages if m.get("role") == "user"], ensure_ascii=False)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        try:
            if "FOLLOW_UP_890" in users:
                self.chunk({"content": "已检查工具结果"}, "stop")
            elif "LOOP_890" in users:
                self.chunk({"tool_calls": [dict(index=0, id=f"repeat-{len(self.server.requests)}",
                    type="function", function=dict(name="read", arguments=json.dumps({"path": "README.md"})))]}, "tool_calls")
            else:
                self.tool("bash", {"command": "rm --help"})
            self.wfile.write(b"data: [DONE]\n\n")
        except (BrokenPipeError, ConnectionResetError):
            pass


class StopProjection(Terminal):
    args = ["--app", "agent", "--permission-mode", "default", "--loop-guard-stop"]

    def launch_agent(self):
        self.server.RequestHandlerClass = StopProjectionModel
        super().launch_agent()

    def current_frame(self):
        from test_image_input import TerminalScreen
        screen = TerminalScreen(self.height, self.width)
        screen.feed(self.output)
        return screen.text()

    def test_esc_denial_compacts_ui_and_preserves_model_result(self):
        self.send("DENIAL_890", "请求运行命令")
        view = self.key("\x1b", "本轮已停止")
        if "描述任务" not in view:
            self.expect("描述任务")
        compact = self.current_frame()
        self.assertIn("已拒绝", compact)
        self.assertNotIn("Do not try to accomplish", compact)
        self.assertEqual(len(self.requests), 1, "拒绝后不得自行续写")
        self.key("\x0f", "Do not try to accomplish")
        self.send("FOLLOW_UP_890", "已检查工具结果")
        tools = [m for m in self.requests[-1]["messages"] if m.get("role") == "tool"]
        self.assertTrue(any("Do not try to accomplish the same thing" in json.dumps(m) for m in tools))
        self.quit()

    def test_loop_stop_compacts_ui_and_preserves_model_result(self):
        view = self.send("LOOP_890", "本轮已停止")
        if "描述任务" not in view:
            self.expect("描述任务")
        compact = self.current_frame()
        self.assertIn("相同参数连续调用", compact)
        self.assertNotIn("The loop guard", compact)
        self.assertNotIn("换一个模型", compact)
        self.key("\x0f", "The loop guard")
        self.send("FOLLOW_UP_890", "已检查工具结果")
        tools = [m for m in self.requests[-1]["messages"] if m.get("role") == "tool"]
        self.assertTrue(any("The loop guard" in json.dumps(m) for m in tools))
        self.quit()


if __name__ == "__main__":
    unittest.main()

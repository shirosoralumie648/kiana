#!/usr/bin/env python3
"""Drive actual branch changes, restoration and credential input through a PTY."""
import json
import subprocess
import unittest

import test_agent_tui as agent
from test_terminal_mouse import Mouse

DOWN = "\x1b[B"
ESC = "\x1b"


def check_restored_input(terminal, prompt):
    # Editing at the cursor proves the text is in the composer, even if an
    # identical prompt is still visible in the transcript. Do not resend it.
    before = len(terminal.requests)
    terminal.key("\x1b[200~_EDIT\x1b[201~", prompt + "_EDIT")
    terminal.key("\x15", "描述任务")
    terminal.assertEqual(len(terminal.requests), before)


class EditModel(agent.Model):
    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["content-length"])))
        self.server.requests.append(request)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        if len(self.server.requests) == 1:
            self.tool("read", {"path": "approval.txt"})
        elif len(self.server.requests) == 2:
            self.chunk({"tool_calls": [dict(index=0, id="write-id", type="function",
                          function=dict(name="write", arguments=json.dumps(
                              dict(path="approval.txt", content="APPROVAL_SENTINEL"))))]}, "tool_calls")
        else:
            self.chunk({"content": "已收到工具结果" if len(self.server.requests) == 3 else "确认完成"}, "stop")
        self.wfile.write(b"data: [DONE]\n\n")


class Restore(Mouse):
    args = ["--app", "agent", "--permission-mode", "default"]

    def launch_agent(self):
        self.server.RequestHandlerClass = EditModel
        subprocess.run(["git", "init", "-q"], cwd=self.project, check=True)
        self.path = self.project / "approval.txt"
        self.path.write_text("BEFORE")
        subprocess.run(["git", "add", "."], cwd=self.project, check=True)
        subprocess.run(["git", "-c", "user.name=Local", "-c", "user.email=local@example.invalid",
                        "commit", "-q", "-m", "initial"], cwd=self.project, check=True)
        super().launch_agent()

    def expect_startup(self):
        if "-r" in self.args:
            self.expect("CHECK_WRITE")
            self.press("\r")
        super().expect_startup()

    def edit(self):
        self.send("CHECK_WRITE", "APPROVAL_SENTINEL")
        answer = self.approve("1", "已收到工具结果")
        self.assertEqual(self.path.read_text(), "APPROVAL_SENTINEL", self.requests[-1]["messages"][-1])
        if "描述任务" not in answer.split("已收到工具结果", 1)[-1]:
            self.expect("描述任务")
        self.assertEqual(len(self.requests), 3)

    def check_conversation(self, retained):
        if not retained:
            check_restored_input(self, "CHECK_WRITE")
        self.send("AFTER_RESTORE", "确认完成")
        messages = self.requests[-1]["messages"]
        self.assertEqual(agent.current_turn(messages)[0], "AFTER_RESTORE")
        self.assertEqual("CHECK_WRITE" in json.dumps(messages), retained)
        self.assertEqual("APPROVAL_SENTINEL" in json.dumps(messages), retained)
        self.quit()

    def test_undo_the_last_edit_and_branch(self):
        self.edit()
        self.send("/undo", "已恢复 1 个文件")
        self.assertEqual(self.path.read_text(), "BEFORE")
        self.check_conversation(False)

    def test_undo_survives_process_exit_and_continue(self):
        self.edit()
        self.send("/undo", "已恢复 1 个文件")
        self.assertEqual(self.path.read_text(), "BEFORE")
        check_restored_input(self, "CHECK_WRITE")
        self.quit()
        self.args = ["--app", "agent", "-c"]
        agent.Terminal.launch_agent(self)
        self.send("AFTER_RESTART", "确认完成")
        self.assertNotIn("CHECK_WRITE", json.dumps(self.requests[-1]["messages"]))
        self.assertNotIn("APPROVAL_SENTINEL", json.dumps(self.requests[-1]["messages"]))
        self.quit()

    def test_rewind_survives_forced_exit_and_resume_picker(self):
        self.edit()
        self.send("/rewind", "回退到问题之前")
        self.key("\r", "回退代码和对话")
        self.key(DOWN + "\r", "已恢复 1 个文件")
        self.proc.kill()
        self.proc.wait(timeout=8)
        self.args = ["--app", "agent", "-r"]
        agent.Terminal.launch_agent(self)
        self.send("AFTER_KILL", "确认完成")
        self.assertNotIn("CHECK_WRITE", json.dumps(self.requests[-1]["messages"]))
        self.assertEqual(self.path.read_text(), "BEFORE")
        self.quit()

    def test_tree_selection_survives_exit_and_resume_command(self):
        self.edit()
        view = self.send("DISCARDED_BY_TREE", "确认完成")
        if "描述任务" not in view.split("确认完成", 1)[-1]:
            self.expect("描述任务")
        self.send("/tree DISCARDED_BY_TREE", "当前分支")
        self.key("\r", "已切换分支")
        self.key("\x03", "描述任务")
        self.quit()

        self.args = ["--app", "agent"]
        agent.Terminal.launch_agent(self)
        self.send("/resume", "CHECK_WRITE")
        self.key("\r", "已恢复会话")
        count = len(self.requests)
        self.send("AFTER_TREE_RESUME", "确认完成")
        messages = json.dumps(self.requests[count]["messages"])
        self.assertIn("CHECK_WRITE", messages)
        self.assertNotIn("DISCARDED_BY_TREE", messages)
        self.assertEqual(self.path.read_text(), "APPROVAL_SENTINEL")
        self.quit()

    def test_explicit_rewind_code_and_conversation(self):
        self.edit()
        self.send("/rewind", "回退到问题之前")
        self.key("\r", "回退代码和对话")
        self.key(DOWN + "\r", "已恢复 1 个文件")
        self.assertEqual(self.path.read_text(), "BEFORE")
        self.check_conversation(False)

    def test_rewind_conversation_only_preserves_file(self):
        self.edit()
        self.send("/rewind", "回退到问题之前")
        self.key("\r", "只回退对话")
        self.key(DOWN * 3 + "\r", "对话已回退")
        self.assertEqual(self.path.read_text(), "APPROVAL_SENTINEL")
        self.check_conversation(False)

    def test_double_escape_and_code_only_preserve_conversation(self):
        self.edit()
        self.key(ESC, "再按一次 Esc")
        self.key(ESC, "回退到问题之前")
        self.key("\r", "只回退代码")
        self.key(DOWN * 2 + "\r", "已恢复 1 个文件")
        self.assertEqual(self.path.read_text(), "BEFORE")
        self.check_conversation(True)

    def test_manual_changes_survive_undo(self):
        self.edit()
        self.path.write_text("MINE")
        self.send("/undo", "手动修改 1 个")
        self.assertEqual(self.path.read_text(), "MINE")
        self.check_conversation(False)

    def test_local_commands_and_invalid_names_never_prompt_a_model(self):
        self.send("/commit", "Nothing to commit")
        self.send("/pr --invalid", "/pr [--dry-run")
        self.send("/memory --help", "kiana memory")
        self.send("/export saved.jsonl", "会话已导出")
        path = self.project / "saved.jsonl"
        self.assertTrue(path.is_file())
        path.write_text("already exists")
        self.send("/export saved.jsonl", "无法新建导出文件")
        self.assertEqual(path.read_text(), "already exists")
        for name in ("share", "import", "clone", "not-a-real-thing"):
            self.send("/" + name, "未知命令")
        self.assertFalse(self.requests)
        self.quit()


class RewindFlowModel(agent.Model):
    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["content-length"])))
        self.server.requests.append(request)
        prompt, results = agent.current_turn(request["messages"])
        step = prompt.removeprefix("WRITE_")
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        try:
            if prompt == "CHECK_LS" and not results:
                self.tool("bash", {"command": "ls"})
            elif prompt == "READ_CONVERSATION":
                self.chunk({"content": "读取会话操作完成"}, "stop")
            elif prompt.startswith("WRITE_") and not results:
                self.tool("read", {"path": "price.py"}, call_id="read-" + step)
            elif prompt.startswith("WRITE_") and len(results) == 1:
                content = f"total = {step if step.isdigit() else '1'}\n"
                if step == "CONFLICT":
                    content += "unchanged = 0\nfee = 1\n"
                self.tool("write", {"path": "price.py", "content": content}, call_id="edit-" + step)
            elif prompt == "WRITE_AND_HOLD":
                self.chunk({"content": "文件已改，正在等待"})
                self.server.release.wait(timeout=20)
                self.chunk({"content": "可以结束"}, "stop")
            elif prompt.startswith("WRITE_"):
                self.chunk({"content": "操作完成 " + step}, "stop")
            else:
                self.chunk({"content": "操作完成"}, "stop")
            self.wfile.write(b"data: [DONE]\n\n")
        except (BrokenPipeError, ConnectionResetError):
            pass


class RewindFlow(Mouse):
    args = ["--app", "agent", "--permission-mode", "default"]
    width = 160

    def launch_agent(self):
        self.server.RequestHandlerClass = RewindFlowModel
        self.price = self.project / "price.py"
        self.price.write_text("total = 0\n")
        if self._testMethodName.endswith(("_in_uncommitted_git", "_in_committed_git")):
            subprocess.run(["git", "init", "-q"], cwd=self.project, check=True)
            subprocess.run(["git", "add", "price.py"], cwd=self.project, check=True)
        if self._testMethodName.endswith("_in_committed_git"):
            subprocess.run(
                [
                    "git",
                    "-c",
                    "user.name=Local",
                    "-c",
                    "user.email=local@example.invalid",
                    "commit",
                    "-q",
                    "-m",
                    "initial",
                ],
                cwd=self.project,
                check=True,
            )
        super().launch_agent()

    def write_price(self, step, answer="操作完成"):
        prompt = "WRITE_" + step
        card = self.send(prompt, "请求修改文件")
        self.assertIn("price.py", card)
        label = answer + " " + step if answer == "操作完成" else answer
        view = self.approve("1", label)
        _, results = agent.current_turn(self.requests[-1]["messages"])
        self.assertEqual([result["tool_call_id"] for result in results], ["read-" + step, "edit-" + step])
        if answer == "操作完成" and "描述任务" not in view.split(label, 1)[-1]:
            self.expect("描述任务")

    def reopen(self):
        self.args = [*type(self).args, "-c"]
        Mouse.launch_agent(self)

    def test_undo_reuses_snapshot_from_earlier_read_only_command(self):
        self.send("CHECK_LS", "请求运行命令")
        if "描述任务" not in self.approve("1", "操作完成").split("操作完成", 1)[-1]:
            self.expect("描述任务")
        self.write_price("1")
        self.assertEqual(self.price.read_text(), "total = 1\n")
        self.send("/undo", "已恢复 1 个文件")
        check_restored_input(self, "WRITE_1")
        self.assertEqual(self.price.read_text(), "total = 0\n")
        self.quit()
        self.reopen()
        # A repaint of CHECK_LS already contains the generic completion text.
        before = len(self.requests)
        self.send("READ_CONVERSATION", "读取会话操作完成")
        self.assertEqual(len(self.requests), before + 1)
        messages = self.requests[before]["messages"]
        prompt, results = agent.current_turn(messages)
        self.assertTrue(prompt == "READ_CONVERSATION", "未收到重开会话后的提问")
        self.assertEqual(len(results), 0)
        history = json.dumps(messages)
        self.assertTrue("CHECK_LS" in history, "缺少撤销前保留的只读轮次")
        for marker in ("WRITE_1", "read-1", "edit-1"):
            self.assertFalse(marker in history, f"撤销后仍有 {marker}")
        self.quit()

    def test_undo_reuses_snapshot_after_git_reset_in_a_new_session(self):
        subprocess.run(["git", "init", "-q"], cwd=self.project, check=True)
        subprocess.run(["git", "add", "price.py"], cwd=self.project, check=True)
        self.write_price("1")
        self.quit()
        subprocess.run(["git", "restore", "--", "price.py"], cwd=self.project, check=True)
        self.assertEqual(self.price.read_text(), "total = 0\n")
        Mouse.launch_agent(self)
        self.write_price("1")
        self.send("/undo", "已恢复 1 个文件")
        check_restored_input(self, "WRITE_1")
        self.assertEqual(self.price.read_text(), "total = 0\n")
        self.quit()

    def test_undo_after_killing_streaming_session(self):
        self.write_price("AND_HOLD", "文件已改，正在等待")
        self.assertEqual(self.price.read_text(), "total = 1\n")
        self.proc.kill()
        self.proc.wait(timeout=8)
        self.server.release.set()
        self.reopen()
        self.send("/undo", "已恢复 1 个文件")
        self.assertEqual(self.price.read_text(), "total = 0\n")
        self.quit()

    def test_undo_without_snapshot_defaults_to_cancel(self):
        if "Esc 停止" in self.send("READ_CONVERSATION", "操作完成"):
            self.expect("描述任务")
        self.send("/undo", "这一轮没有代码快照")
        self.key("\r", "描述任务")
        self.send("/undo", "这一轮没有代码快照")
        self.key(DOWN + "\r", "对话已回退")
        check_restored_input(self, "READ_CONVERSATION")
        self.assertEqual(self.price.read_text(), "total = 0\n")
        self.quit()

    def assert_recovery_copy(self, view, content):
        archives = self.root.rglob(".kiana-rewind-*/original/price.py")
        matches = [archive for archive in archives if str(archive) in view]
        self.assertTrue(matches, "终端没有显示可找到的原文件路径")
        self.assertTrue(any(archive.read_text() == content for archive in matches))

    def three_undos_keep_the_users_appended_function_and_redo_one(self):
        for step in ("1", "2", "3"):
            self.write_price(step)
        appended = "\ndef mine():\n    return 42\n"
        self.price.write_text(self.price.read_text() + appended)
        for expected in ("2", "1", "0"):
            original = self.price.read_text()
            view = self.send("/undo", "已保留原文件备份")
            self.assertIn("已恢复 1 个文件", view)
            self.assert_recovery_copy(view, original)
            check_restored_input(self, f"WRITE_{int(expected) + 1}")
            self.assertEqual(self.price.read_text(), f"total = {expected}\n" + appended)
        original = self.price.read_text()
        view = self.send("/redo", "已保留原文件备份")
        self.assertIn("已撤回上次撤销", view)
        self.assert_recovery_copy(view, original)
        self.assertEqual(self.price.read_text(), "total = 1\n" + appended)
        self.quit()

    def test_three_undos_keep_manual_function_without_git(self):
        self.three_undos_keep_the_users_appended_function_and_redo_one()

    def test_three_undos_keep_manual_function_in_uncommitted_git(self):
        self.three_undos_keep_the_users_appended_function_and_redo_one()

    def test_three_undos_keep_manual_function_in_committed_git(self):
        self.three_undos_keep_the_users_appended_function_and_redo_one()

    def test_undo_same_line_conflict_preserves_file_and_reports_remaining_changes(self):
        self.price.write_text("total = 0\nunchanged = 0\nfee = 0\n")
        self.write_price("CONFLICT")
        self.assertEqual(self.price.read_text(), "total = 1\nunchanged = 0\nfee = 1\n")
        manual = "total = 100  # 手写内容\nunchanged = 0\nfee = 1\n"
        self.price.write_text(manual)
        view = self.send("/undo", "没恢复")
        self.assertEqual(self.price.read_text(), manual)
        self.assertIn("price.py", view)
        self.assertIn("第 1 行冲突", view)
        self.assertIn("Agent 的改动仍保留", view)
        self.assertIn("第 3 行", view)
        check_restored_input(self, "WRITE_CONFLICT")
        self.quit()


class ShellUndoModel(agent.Model):
    # `command` is the HTTP method on a request handler, so it needs its own name.
    shell_command = "mv check.py renamed.py"

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["content-length"])))
        self.server.requests.append(request)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        if len(self.server.requests) >= 2:
            self.chunk({"content": "命令已完成"}, "stop")
        else:
            self.tool("bash", {"command": self.shell_command})
        self.wfile.write(b"data: [DONE]\n\n")


class ShellUndoRestore(Mouse):
    args = ["--app", "agent", "--permission-mode", "default"]
    command = "mv check.py renamed.py"

    def launch_agent(self):
        subprocess.run(["git", "init", "-q"], cwd=self.project, check=True)
        self.check = self.project / "check.py"
        self.check.write_text("print('ok')\n")
        self.renamed = self.project / "renamed.py"
        subprocess.run(["git", "add", "."], cwd=self.project, check=True)
        subprocess.run(["git", "-c", "user.name=Local", "-c", "user.email=local@example.invalid",
                        "commit", "-q", "-m", "initial"], cwd=self.project, check=True)
        super().launch_agent()
        self.server.requests.clear()
        self.server.RequestHandlerClass = self.make_model(self.command)

    @staticmethod
    def make_model(command):
        return type("BoundShellUndoModel", (ShellUndoModel,), {"shell_command": command})

    def run_command(self, prompt):
        self.send(prompt, "请求运行命令")
        self.approve("1", "命令已完成")
        self.expect("描述任务")

    def test_undo_restores_bash_change_and_redo_restores_after_undo(self):
        self.run_command("CHECK_RENAME")
        self.assertFalse(self.check.exists())
        self.assertEqual(self.renamed.read_text(), "print('ok')\n")
        self.send("/undo", "已恢复 2 个文件")
        self.assertTrue(self.check.is_file())
        self.assertEqual(self.check.read_text(), "print('ok')\n")
        self.assertFalse(self.renamed.exists())
        check_restored_input(self, "CHECK_RENAME")
        self.send("/redo", "已撤回上次撤销")
        self.assertFalse(self.check.exists())
        self.assertTrue(self.renamed.is_file())
        self.quit()

    def test_undo_keeps_user_edit_on_renamed_file_and_lists_name(self):
        self.run_command("CHECK_RENAME")
        self.renamed.write_text("USER_EDIT_CONTENT\n")
        view = self.send("/undo", "没恢复")
        self.assertIn("renamed.py", view)
        self.assertEqual(self.renamed.read_text(), "USER_EDIT_CONTENT\n")
        self.assertFalse(self.check.exists())
        check_restored_input(self, "CHECK_RENAME")
        self.quit()


class GitMvUndoRestore(ShellUndoRestore):
    command = "git mv check.py renamed.py"

    def launch_agent(self):
        # The sandbox keeps .git read-only by default, so git mv would fail before
        # there is anything to undo.
        path = self.root / "agent" / "settings.json"
        settings = json.loads(path.read_text())
        settings["sandbox"] = {"filesystem": {"protectDefaults": False}}
        path.write_text(json.dumps(settings))
        super().launch_agent()


class RemoveUndoRestore(ShellUndoRestore):
    command = "rm check.py"

    def test_undo_restores_bash_change_and_redo_restores_after_undo(self):
        self.run_command("CHECK_REMOVE")
        self.assertFalse(self.check.exists())
        self.send("/undo", "已恢复 1 个文件")
        self.assertEqual(self.check.read_text(), "print('ok')\n")
        check_restored_input(self, "CHECK_REMOVE")
        self.send("/redo", "已撤回上次撤销")
        self.assertFalse(self.check.exists())
        self.quit()

    def test_undo_keeps_user_edit_on_renamed_file_and_lists_name(self):
        pass


class Trust(agent.ProjectTrust):
    def test_loads_previous_denial_after_trust(self):
        self.press(DOWN * 2 + "\r")
        self.expect("Kiana Agent")
        self.send("/trust", "选择项目信任范围")
        self.key(DOWN + "\r", "已重载项目资源")
        self.send("/context all", "AGENTS.md")
        self.send("核对项目指令", "确认完成")
        self.assertIn("STARTUP_TRUST_SENTINEL", json.dumps(self.requests[-1]))
        self.quit()


class LocalProvider(agent.Model):
    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(b'{"data":[{"id":"local-test","context_length":64000}]}')

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["content-length"])))
        self.server.requests.append(request)
        self.server.auth.append(self.headers.get("authorization"))
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        text = json.dumps(request["messages"],ensure_ascii=False)
        if "HOLD_CURRENT_TURN" in text and "COMPACTION_INSTRUCTION" not in text:
            self.chunk({"content": "WAITING_NOW"})
            self.server.release.wait(timeout=12)
            return
        if "AFTER_COMPACTION" in text:
            self.chunk({"content": "AFTER_ACK"}, "stop")
        elif "Draft the complete AGENTS.md" in text:
            self.chunk({"content": "# Project notes\n\nRun the tests with pytest."}, "stop")
        elif "COMPACTION_INSTRUCTION" in text:
            self.chunk({"content": "SAVED_SUMMARY - user is testing compact."}, "stop")
        else:
            self.chunk({"content": "local response " + " ".join(f"data{n}" for n in range(500)) + " END_FIXTURE"}, "stop")
        self.wfile.write(b"data: [DONE]\n\n")


class Project(agent.Terminal):
    def launch_agent(self):
        self.server.RequestHandlerClass = LocalProvider
        self.server.auth = []
        cfg = self.root / "agent" / "settings.json"
        settings = json.loads(cfg.read_text())
        settings["compaction"] = {"keepRecentTokens": 60, "reserveTokens": 2048}
        settings["credentials"] = {"store": "file"}
        if self._testMethodName.startswith("test_login_"):
            self.cli[1] = "--no-mcp"
            self.env["KIANA_SKIP_VERSION_CHECK"] = "1"
            self.env.pop("KIANA_OFFLINE", None)
        cfg.write_text(json.dumps(settings))
        super().launch_agent()

    def test_login_secret_never_enters_chat_and_logout_removes_it(self):
        self.send("/login", "登录渠道")
        self.key("fixture", "1 / 1")
        self.key("\r", "输入 API 密钥")
        key = "never-print-this-test-secret"
        self.key("\x1b[200~" + key + "\x1b[201~", "••••")
        self.key("\r", "已登录 fixture")
        view = self.send("FIRST_AUTH", "END_FIXTURE")
        if "Esc 停止" in view:
            self.expect("描述任务")
        self.assertEqual(self.server.auth[-1], "Bearer " + key)
        self.assertNotIn(key.encode(), self.output)
        self.assertNotIn(key, json.dumps(self.requests))
        auth = self.root / "agent" / "auth.json"
        self.assertIn(key, auth.read_text())
        self.send("/logout fixture", "移除凭据")
        self.key(DOWN + "\r", "已退出 fixture")
        self.assertTrue(not auth.exists() or key not in auth.read_text())
        self.assertNotIn(key.encode(), self.output)
        self.quit()

    def test_cancel_login_does_not_restore_secret_as_a_draft(self):
        self.send("/login fixture", "输入 API 密钥")
        self.key("\x1b[200~cancelled-secret\x1b[201~", "••••")
        self.key(ESC, "描述任务")
        self.send("confirm cancel", "END_FIXTURE")
        self.assertNotIn(b"cancelled-secret", self.output)
        self.assertNotIn("cancelled-secret", json.dumps(self.requests))
        self.quit()

    def test_init_preview_is_isolated_and_explicit(self):
        path = self.project / "AGENTS.md"
        for reject in (True,False):
            self.send("/init", "Project notes")
            self.assertFalse(path.exists())
            self.assertIn("LOCAL_READ_RESULT", json.dumps(self.requests[-1]))
            self.assertFalse(self.requests[-1].get("tools"))
            if reject:
                self.key("n", "文件未变")
                self.assertFalse(path.exists())
            else:
                self.key("y", "已写入 AGENTS.md")
        self.assertEqual(path.read_text(), "# Project notes\n\nRun the tests with pytest.\n")
        self.quit()

    def test_init_cannot_replace_a_concurrently_created_file(self):
        self.send("/init", "Project notes")
        path = self.project / "AGENTS.md"
        path.write_text("manual change")
        self.key("y", "原文件已变化")
        self.assertEqual(path.read_text(), "manual change")
        self.key(ESC, "文件未变")
        self.quit()

    def test_compact_aborts_an_active_turn_before_requesting_its_summary(self):
        for i in range(3):
            view = self.send(f"ACTIVE-{i}", "END_FIXTURE")
            if "Esc 停止" in view:
                self.expect("描述任务")
        self.send("HOLD_CURRENT_TURN", "WAITING_NOW")
        self.send("/compact COMPACTION_INSTRUCTION", "正在停止")
        self.expect("，保留最近 ", timeout=20)
        self.assertIn("COMPACTION_INSTRUCTION", json.dumps(self.requests[-1]))
        self.server.release.set()
        self.quit()

    def test_compact_passes_instructions_and_reduces_next_context(self):
        for i in range(4):
            view = self.send(f"ROUND-{i}", "END_FIXTURE")
            if "Esc 停止" in view:
                self.expect("描述任务")
        before = len(json.dumps(self.requests[-1]["messages"]))
        self.key("\x1b[200~/compact COMPACTION_INSTRUCTION\x1b[201~\r", "正在压缩")
        self.expect("，保留最近 ", timeout=28)
        self.assertIn("COMPACTION_INSTRUCTION", json.dumps(self.requests[-1]))
        self.send("AFTER_COMPACTION", "AFTER_ACK")
        after = json.dumps(self.requests[-1]["messages"])
        self.assertIn("SAVED_SUMMARY", after)
        self.assertLess(len(after), before)
        self.quit()


if __name__ == "__main__":
    unittest.main()

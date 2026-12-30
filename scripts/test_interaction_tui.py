#!/usr/bin/env python3
"""Exercise typing, visible queues and stop/retry via a PTY and loopback SSE."""
import json
import subprocess
import unittest

import test_agent_tui as agent
from test_terminal_mouse import Mouse

UP = "\x1b[A"
CTRL_R = "\x12"
CTRL_S = "\x13"
CTRL_Z = "\x1a"
CTRL_Q = "\x11"
ESC = "\x1b"
HOME = "\x1bOP"
TASKS = "\x1bOQ"


class DelayedModel(agent.Model):
    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["content-length"])))
        self.server.requests.append(request)
        n = len(self.server.requests)
        first = json.dumps(request, ensure_ascii=False)
        if n == 1 and "FAIL_FIRST" in first:
            self.server.release.wait(timeout=12)
            self.send_response(400)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(b'{"error":{"message":"REJECTED_INPUT","type":"invalid_request_error"}}')
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        try:
            if (n == 1 and "WAIT_FIRST" in first) or (n == 2 and "WAIT_SECOND" in first):
                self.chunk({"reasoning_content": "HIDDEN_REASONING_TEST"})
                self.chunk({"content": "先返回第一部分"})
                self.server.release.wait(timeout=12)
            self.chunk({"content": f"第{n}次答复完成"}, "stop")
            self.wfile.write(b"data: [DONE]\n\n")
        except (BrokenPipeError, ConnectionResetError):
            pass


class Session(Mouse):
    def launch_agent(self):
        # This suite verifies that *hidden* provider summaries never reach the PTY,
        # even for a single stream frame. Default collapse is covered in test_agent_blocks.
        path = self.root / "agent" / "settings.json"
        settings = json.loads(path.read_text())
        settings["ui"] = {"thinking": "hidden"}
        path.write_text(json.dumps(settings))
        super().launch_agent()

    def start(self):
        super().start()
        self.server.RequestHandlerClass = DelayedModel

    def snapshot(self):
        return "\n".join(self.rows().values())

    def user_request(self, n):
        users = [m for m in self.requests[n - 1]["messages"] if m["role"] == "user"]
        return json.dumps(users[-1], ensure_ascii=False)

    def agent_idle(self):
        # Text deltas precede agent_settled. Only idle-only actions need this.
        if "Esc 停止" in self.snapshot():
            self.expect("描述任务")

    def queue_burst(self, separator):
        self.waiting()
        messages = [f"BURST_{i:02d}" for i in range(16)]
        self.key("".join(f"\x1b[200~{s}\x1b[201~{separator}" for s in messages), "排队中 16")
        self.key("继续写草稿", "继续写草稿")
        self.assertEqual(len(self.requests), 1)
        self.server.release.set()
        self.expect("第17次答复完成", timeout=45)
        self.assertEqual(len(self.requests), 17)
        for pos, message in enumerate(messages, 2):
            self.assertIn(message, self.user_request(pos))
        self.assertIn("继续写草稿", self.snapshot())
        self.assertNotIn("继续写草稿", json.dumps(self.requests, ensure_ascii=False))
        self.key(CTRL_S, "取回暂存")
        self.quit()

    def small_window(self):
        self.waiting()
        for index, text in enumerate(["FIRST", "SECOND"], 1):
            self.key(text + "\t", f"排队中 {index}")
        self.key("SAVED" + CTRL_S, "取回暂存")
        self.key("\x1b[200~aaa\rbbb\rccc\rddd\x1b[201~", "ddd")
        self.size(10, 36)
        for _ in range(6):
            self.expect("排队中 2")
            if len(self.rows()) == 10:
                break
        self.assertEqual(len(self.rows()), 10)
        for label in ["先返回第一部分", "取回暂存", "排队中 2", "ddd", "Esc 停止"]:
            self.assertIn(label, self.snapshot())
        self.point("Ctrl+Q", "已暂停")
        self.assertEqual(len(self.requests), 1)
        self.key("\x15", "已暂停")
        self.quit()

    def waiting(self):
        self.send("WAIT_FIRST", "先返回第一部分")
        self.assertEqual(len(self.requests), 1)
        self.assertFalse(self.server.release.is_set())
        self.assertNotIn(b"HIDDEN_REASONING_TEST", self.output)


class AgentInteraction(Session):
    def test_small_window_keeps_reply_queue_and_editor_accessible(self):
        self.small_window()

    def test_click_stash_and_recall_then_undo_without_sending(self):
        self.send("HISTORY_MATCH", "第1次答复完成")
        self.agent_idle()
        self.key("我的草稿", "Ctrl+S 暂存")
        self.point("Ctrl+S 暂存", "取回暂存")
        self.point("取回暂存", "Ctrl+S 暂存")
        self.point("Ctrl+R 历史", "输入历史")
        self.key("\r", "Ctrl+S 暂存")
        self.assertNotIn("我的草稿", self.snapshot())
        self.key(CTRL_Z, "我的草稿")
        self.assertEqual(len(self.requests), 1)
        self.key("\x15", "描述任务")
        self.quit()

    def test_queue_sends_in_order_only_after_settlement_and_preserves_draft(self):
        self.waiting()
        self.key("FOLLOW_A\t", "排队中 1")
        self.key("FOLLOW_B\t", "排队中 2")
        self.key("UNSENT_DRAFT", "UNSENT_DRAFT")
        self.assertEqual(len(self.requests), 1)
        self.server.release.set()
        self.expect("第3次答复完成")
        self.assertEqual(len(self.requests), 3)
        self.assertIn("FOLLOW_A", self.user_request(2))
        self.assertIn("FOLLOW_B", self.user_request(3))
        self.assertNotIn("UNSENT_DRAFT", json.dumps(self.requests))
        self.assertIn("UNSENT_DRAFT", self.snapshot())
        self.key("\x15", "描述任务")
        self.quit()

    def test_live_correction_arrives_before_queued_followup(self):
        self.waiting()
        self.key("NEXT_TURN\t", "排队中 1")
        self.send("ADD_NOW", "ADD_NOW")
        self.assertEqual(len(self.requests), 1)
        self.server.release.set()
        self.expect("第3次答复完成")
        self.assertIn("ADD_NOW", self.user_request(2))
        self.assertIn("NEXT_TURN", self.user_request(3))
        self.assertEqual(len(self.requests), 3)
        self.quit()

    def test_enter_on_last_delta_does_not_strand_or_repeat_input(self):
        for n in range(1, 10):
            message = f"QUICK_{n:02d}"
            self.send(message, f"第{n}次答复完成")
            self.assertEqual(len(self.requests), n)
            self.assertIn(message, self.user_request(n))
        self.quit()

    def test_queue_click_edit_pause_and_continue(self):
        self.waiting()
        self.key("EDIT_ME", "EDIT_ME")
        self.point("Tab 排队", "排队中 1", index=-1)
        self.point("EDIT_ME", "Enter 追加")
        self.assertNotIn("排队中", self.snapshot())
        self.key("_EDITED\t", "排队中 1")
        self.point("Ctrl+Q 暂停", "已暂停")
        self.server.release.set()
        self.expect("第1次答复完成")
        self.assertEqual(len(self.requests), 1)
        self.key(CTRL_Q, "第2次答复完成")
        self.assertIn("EDIT_ME_EDITED", self.user_request(2))
        self.quit()

    def test_full_agent_queue_drains_in_order(self):
        self.queue_burst("\t")

    def test_full_queue_retains_the_unsent_seventeenth_draft(self):
        self.waiting()
        for i in range(1, 17):
            self.key(f"QUEUED_{i:02d}\t", f"排队中 {i}")
        self.key("NEVER_QUEUED\t", "已有 16 条消息排队")
        self.assertIn("NEVER_QUEUED", self.snapshot())
        self.assertIn("QUEUED_01", self.snapshot())
        self.assertIn("QUEUED_16", self.snapshot())
        self.key(CTRL_S, "取回暂存")
        self.key(UP, "排队中 15")
        self.assertIn("QUEUED_16", self.snapshot())
        self.assertEqual(len(self.requests), 1)
        self.key("\x15", "排队中 15")
        self.quit()

    def test_stop_pauses_and_up_recovers_last_queued_prompt(self):
        self.waiting()
        self.key("AFTER_STOP\t", "排队中 1")
        self.key(ESC, "本轮已停止")
        self.assertIn("已暂停", self.snapshot())
        self.server.release.set()
        self.key(UP, "AFTER_STOP")
        self.key("_RETRIEVED", "AFTER_STOP_RETRIEVED")
        self.assertEqual(len(self.requests), 1)
        self.key("\x15", "描述任务")
        self.quit()

    def test_rejected_prompt_pauses_followup_without_losing_new_text(self):
        self.send("FAIL_FIRST", "Esc 停止")
        self.key("REVIEW_BEFORE_RETRY\t", "排队中 1")
        self.key("MY_NEXT_DRAFT", "MY_NEXT_DRAFT")
        self.server.release.set()
        self.expect("已暂停")
        self.assertIn("MY_NEXT_DRAFT", self.snapshot())
        self.assertIn("REVIEW_BEFORE_RETRY", self.snapshot())
        self.key(CTRL_S, "取回暂存")
        self.key(UP, "REVIEW_BEFORE_RETRY")
        self.assertNotIn("已暂停", self.snapshot())
        self.assertEqual(len(self.requests), 1)
        self.key("\x15", "描述任务")
        self.quit()

    def test_pause_after_model_change_needs_manual_check(self):
        self.waiting()
        self.key("FOR_FIRST_MODEL\t", "排队中 1")
        self.key(CTRL_Q, "已暂停")
        self.server.release.set()
        self.expect("第1次答复完成")
        self.agent_idle()
        self.send("/model fixture/local-second", "切换模型报价")
        self.key("\r", "已切换至")
        self.key(CTRL_Q, "核对后再发送")
        self.assertEqual(len(self.requests), 1)
        self.key(UP, "FOR_FIRST_MODEL")
        self.key("\x15", "描述任务")
        self.quit()

    def test_stash_exchanges_cursor_and_undo_state_without_sending(self):
        self.key("画图\x1b[D", "画图")
        self.key(CTRL_S, "取回暂存")
        self.key("草稿二", "草稿二")
        self.point("取回暂存", "画图")
        self.key("个", "画个图")
        self.key(CTRL_Z, "画图")
        self.key("\x1bz", "画个图")
        self.key(CTRL_S, "草稿二")
        self.assertIn("画个图", self.snapshot())
        self.assertFalse(self.requests)
        self.key("\x15", "描述任务")
        self.quit()

    def test_wrap_moves_on_screen_before_history(self):
        self.size(18, 41)  # 41 - 2 margins - last column - 4 prompt/padding = 34
        self.expect("描述任务")
        self.key("A" * 34 + "结束", "结束")
        self.key(UP + "改", "AAAA改AAA")
        self.key("\r", "第1次答复完成")
        self.assertIn("AAAA改" + "A" * 30 + "结束", self.user_request(1))
        self.quit()


class PathHints(Session):
    def test_partial_name_search_stays_local_and_replaces_only_the_reference(self):
        docs = self.project / "guide"
        docs.mkdir()
        referenced = docs / "工具 说明.md"
        referenced.write_text("BEFORE_SEND_BODY")
        (docs / "other.txt").write_text("UNRELATED")
        self.key("看一下 @说明", "guide/工具 说明.md")
        self.assertNotIn("BEFORE_SEND_BODY", self.snapshot())
        self.key("\x1b[C", '@"guide/工具 说明.md"')
        self.key("吧", '看一下 @"guide/工具 说明.md" 吧')
        self.assertFalse(self.requests)
        self.assertNotIn(b"BEFORE_SEND_BODY", self.output)
        self.assertNotIn(b"UNRELATED", self.output)
        referenced.write_text("SELECTED_FILE_BODY")
        self.key("\r", "第1次答复完成")
        self.assertEqual(len(self.requests), 1)
        request = self.user_request(1)
        self.assertIn("SELECTED_FILE_BODY", request)
        whole_request = json.dumps(self.requests[0], ensure_ascii=False)
        self.assertNotIn("BEFORE_SEND_BODY", whole_request)
        self.assertNotIn("UNRELATED", whole_request)
        self.quit()

    def test_ignore_rules_symlinks_click_and_escape(self):
        docs = self.project / "notes"
        docs.mkdir()
        (docs / "found.md").write_text("inside")
        (self.project / ".gitignore").write_text("excluded-found.md\n")
        (self.project / "excluded-found.md").write_text("not offered")
        (self.root / "outside-found.md").write_text("outside")
        (self.project / "link").symlink_to(self.root)
        self.key("@found", "notes/found.md")
        self.assertNotIn("excluded-found", self.snapshot())
        self.assertNotIn("outside-found", self.snapshot())
        self.key(ESC, "@found")
        self.assertNotIn("notes/found.md", self.snapshot())
        self.key(".m", "notes/found.md")
        self.point("notes/found.md", "@notes/found.md")
        self.key(CTRL_Z, "@found.m")
        self.key("\x15", "描述任务")
        self.assertFalse(self.requests)
        self.quit()


class DiffView(Session):
    def git(self, *args):
        return subprocess.run(["git", *args], cwd=self.project, check=True, capture_output=True,
                              env={**self.env, "GIT_CONFIG_NOSYSTEM": "1"}).stdout

    def prepare(self):
        self.git("init", "-q")
        self.git("add", "README.md")
        self.git("-c", "user.name=Kiana", "-c", "user.email=tui@example.invalid",
                 "commit", "-qm", "test fixture")

    def test_click_scope_switch_and_refresh_preserve_draft_and_do_not_send_patch(self):
        self.prepare()
        path = self.project / "README.md"
        path.write_text("INDEX_ONLY\n")
        self.git("add", "README.md")
        path.write_text("WORKING_ONLY\n")
        (self.project / "untracked.md").write_text("UNTRACKED_PRIVATE_TEXT\n")
        self.key("DRAFT_BEFORE_REVIEW", "DRAFT_BEFORE_REVIEW")
        self.key("\x10diff", "查看当前目录的 Git 改动")
        self.key("\r", "+WORKING_ONLY")
        self.assertNotIn("INDEX_ONLY", self.snapshot())
        self.point("已暂存", "+INDEX_ONLY")
        self.assertNotIn("WORKING_ONLY", self.snapshot())
        self.point("未暂存", "-INDEX_ONLY")
        self.assertIn("+WORKING_ONLY", self.snapshot())
        path.write_text("WORKING_REFRESHED\x1b]52;c;VEVTVA==\x07\n")
        self.point("R 刷新", "+WORKING_REFRESHED")
        self.assertNotIn(b"\x1b]52", self.output)
        self.assertNotIn(b"UNTRACKED_PRIVATE_TEXT", self.output)
        self.point("Esc 返回", "DRAFT_BEFORE_REVIEW")
        self.assertFalse(self.requests)
        self.key("\r", "第1次答复完成")
        self.assertIn("DRAFT_BEFORE_REVIEW", self.user_request(1))
        self.assertNotIn("WORKING_REFRESHED", json.dumps(self.requests))
        self.quit()

    def test_command_with_pasted_newline_needs_explicit_confirmation(self):
        self.key("\x10\x1b[200~diff\r\x1b[201~", "检测到换行")
        self.assertNotIn("当前目录不在 Git 仓库中", self.snapshot())
        self.point("Enter 执行命令", "当前目录不在 Git 仓库中")
        self.key(ESC, "描述任务")
        self.assertFalse(self.requests)
        self.quit()

    def test_empty_unborn_and_non_git_views(self):
        self.point("查看改动", "当前目录不在 Git 仓库中")
        self.git("init", "-q")
        self.key("r", "当前范围没有已跟踪文件的改动")
        self.git("add", "README.md")
        self.key("r", "+LOCAL_READ_RESULT")
        self.key("\t", "当前范围没有已跟踪文件的改动")
        self.key(ESC, "描述任务")
        self.send("/diff staged", "+LOCAL_READ_RESULT")
        self.size(10, 36)
        self.expect("Esc 返回")
        self.point("返回", "描述任务")
        self.assertFalse(self.requests)
        self.quit()

    def test_directory_boundary_and_truncated_utf8_patch(self):
        self.git("init", "-q", "..")
        (self.root / "sibling.txt").write_text("OUTSIDE_CURRENT_DIR\n")
        self.git("add", "README.md", "../sibling.txt")
        self.send("/diff", "+LOCAL_READ_RESULT")
        self.assertNotIn(b"OUTSIDE_CURRENT_DIR", self.output)
        path = self.project / "README.md"
        path.write_text("BEGIN_PATCH" + "文" * 40000 + "AFTER_LIMIT\n")
        self.key("r", "差异过长")
        self.assertIn("BEGIN_PATCH", self.snapshot())
        self.key("\x1b[F", "差异过长")
        self.assertNotIn(b"AFTER_LIMIT", self.output)
        self.assertNotIn(b"OUTSIDE_CURRENT_DIR", self.output)
        self.key(ESC, "描述任务")
        self.assertFalse(self.requests)
        self.quit()

    def test_navigate_files_and_scroll_during_stream(self):
        self.prepare()
        (self.project / "README.md").write_text("".join(f"LINE-{i:02}\n" for i in range(70)))
        (self.project / "验收步骤.md").write_text("SECOND_DIFF_FILE\n")
        self.git("add", "验收步骤.md")
        self.waiting()
        self.key("FOLLOW_UP\t", "排队中 1")
        self.send("/diff", "+LINE-00")
        self.assertIn("任务进行中", self.snapshot())
        self.point("LINE-00", "Git 改动", button=65)
        self.assertNotIn("diff --git", self.snapshot())
        self.point("下一文件", "+SECOND_DIFF_FILE")
        self.assertIn("验收步骤.md", self.snapshot())
        self.assertNotIn("LINE-69", self.snapshot())
        self.key("p", "+LINE-00")
        self.key("\x1b[6~", "Git 改动")
        self.assertNotIn("LINE-00", self.snapshot())
        self.server.release.set()
        self.expect("排队消息未发送")
        self.assertEqual(len(self.requests), 1)
        self.key(ESC, "第2次答复完成")
        self.assertIn("FOLLOW_UP", self.user_request(2))
        self.assertNotIn("SECOND_DIFF_FILE", json.dumps(self.requests))
        self.quit()


class AgentSessions(Session):
    def test_browse_during_a_turn_but_switch_only_after_it_settles(self):
        self.send("ORIGINAL_QUESTION", "第1次答复完成")
        self.agent_idle()
        self.send("/rename FIRST_ROOM", "已更新会话名称")
        self.key("\x0e", "已新建会话")
        self.key("\x07", "FIRST_ROOM")
        self.key(ESC, "描述任务")
        self.send("WAIT_SECOND", "先返回第一部分")
        self.key("\x07", "FIRST_ROOM")
        self.key("FIRST_ROOM", "本轮结束后可切换")
        self.key("\r", "仍有请求在处理")
        self.assertEqual(len(self.requests), 2)
        self.server.release.set()
        self.expect("Enter 恢复会话")
        self.key("\r", "已恢复会话")
        self.assertIn("ORIGINAL_QUESTION", self.snapshot())
        self.assertNotIn("WAIT_SECOND", self.snapshot())
        self.quit()

    def test_switch_session_restores_the_right_context_and_unsent_draft(self):
        self.send("FIRST_SESSION_MESSAGE", "第1次答复完成")
        self.agent_idle()
        self.send("/rename 苹果会话", "已更新会话名称")
        self.key("DRAFT_IN_1", "DRAFT_IN_1")
        self.key("\x0e", "已新建会话")
        self.assertNotIn("DRAFT_IN_1", self.snapshot())
        self.assertNotIn("FIRST_SESSION_MESSAGE", self.snapshot())
        self.send("SECOND_SESSION_MESSAGE", "第2次答复完成")
        self.assertNotIn("FIRST_SESSION_MESSAGE", json.dumps(self.requests[1]))
        self.key("\x07", "苹果会话")
        self.key("苹果", "苹果会话")
        self.point("苹果会话", "已恢复会话")
        self.assertIn("DRAFT_IN_1", self.snapshot())
        self.assertIn("FIRST_SESSION_MESSAGE", self.snapshot())
        self.assertNotIn("SECOND_SESSION_MESSAGE", self.snapshot())
        self.key("\r", "第3次答复完成")
        request = json.dumps(self.requests[2])
        self.assertIn("FIRST_SESSION_MESSAGE", request)
        self.assertIn("DRAFT_IN_1", request)
        self.assertNotIn("SECOND_SESSION_MESSAGE", request)
        self.quit()

    def test_paused_queue_is_private_to_the_original_conversation(self):
        self.waiting()
        self.key("FIRST_ROOM_QUEUE\t", "排队中 1")
        self.key(CTRL_Q, "已暂停")
        self.server.release.set()
        self.expect("第1次答复完成")
        self.agent_idle()
        self.send("/rename ORIGINAL_ROOM", "已更新会话名称")
        self.key("\x0e", "已新建会话")
        self.assertNotIn("FIRST_ROOM_QUEUE", self.snapshot())
        self.send("SECOND_ROOM", "第2次答复完成")
        self.assertNotIn("FIRST_ROOM_QUEUE", json.dumps(self.requests[1]))
        self.agent_idle()
        self.send("/resume ORIGINAL_ROOM", "1 / 1")
        self.key("\r", "已恢复会话")
        self.assertIn("已暂停", self.snapshot())
        self.assertIn("FIRST_ROOM_QUEUE", self.snapshot())
        self.assertEqual(len(self.requests), 2)
        self.key(CTRL_Q, "第3次答复完成")
        self.assertIn("FIRST_ROOM_QUEUE", self.user_request(3))
        self.assertNotIn("SECOND_ROOM", json.dumps(self.requests[2]))
        self.quit()

    def test_fork_offers_edit_before_resubmission_and_keeps_project_files(self):
        marker = self.project / "README.md"
        self.send("BEFORE_FORK", "第1次答复完成")
        self.send("CHANGE_THIS", "第2次答复完成")
        self.agent_idle()
        marker.write_text("new uncommitted version")
        self.send("/fork", "从问题之前创建分支")
        self.key("\r", "已创建分支")
        self.assertEqual(len(self.requests), 2)
        self.assertIn("CHANGE_THIS", self.snapshot())
        self.assertEqual(marker.read_text(), "new uncommitted version")
        self.key("_NEW", "CHANGE_THIS_NEW")
        self.key("\r", "第3次答复完成")
        self.assertIn("BEFORE_FORK", json.dumps(self.requests[2]))
        self.assertIn("CHANGE_THIS_NEW", self.user_request(3))
        self.assertNotIn("第2次答复完成", json.dumps(self.requests[2], ensure_ascii=False))
        self.quit()

    def test_no_project_switch_through_an_unmatched_path(self):
        self.send("STAY_HERE", "第1次答复完成")
        self.send("/resume ../../outside.jsonl", "没有匹配项")
        self.key("\r", "请选择")
        self.key(ESC, "STAY_HERE")
        self.assertFalse((self.project.parent / "outside.jsonl").exists())
        self.assertEqual(len(self.requests), 1)
        self.quit()


class ToolRows(Mouse):
    def test_click_header_of_long_tool_pins_the_view_and_can_collapse(self):
        (self.project / "README.md").write_text("\n".join(f"long-output-{i}" for i in range(80)))
        self.send("SHOW_TOOL", "已收到工具结果")
        self.point("README.md", "long-output-0")
        self.assertNotIn("long-output-79", "\n".join(self.rows().values()))
        self.point("README.md", "已收到工具结果")
        self.assertNotIn("long-output-0", "\n".join(self.rows().values()))
        self.key("\x1bo", "long-output-0")
        self.key("\x1bo", "已收到工具结果")
        self.assertEqual(len(self.requests), 2)
        self.quit()


class WorkInteraction(Session):
    args = ["work"]

    def test_small_window_keeps_reply_queue_and_editor_accessible(self):
        self.small_window()

    def test_full_home_queue_drains_in_order(self):
        self.queue_burst("\t")

    def test_work_streams_and_replies_in_order(self):
        self.waiting()
        self.key("HOME_FOLLOW\t", "排队中 1")
        self.assertEqual(len(self.requests), 1)
        self.server.release.set()
        self.expect("第2次答复完成")
        self.assertEqual(len(self.requests), 2)
        self.assertIn("HOME_FOLLOW", self.user_request(2))
        self.assertNotIn(b"HIDDEN_REASONING_TEST", self.output)
        self.quit()

    def test_navigation_keeps_home_follow_up_private_and_paused(self):
        self.waiting()
        self.key("HOME_ONLY\t", "排队中 1")
        self.key(TASKS, "任务")
        self.assertNotIn("HOME_ONLY", self.snapshot())
        self.assertNotIn("先返回第一部分", self.snapshot())
        self.server.release.set()
        self.expect("管家已回复")
        self.key(HOME, "已暂停")
        self.key(UP, "HOME_ONLY")
        self.key("_RECOVERED", "HOME_ONLY_RECOVERED")
        self.assertEqual(len(self.requests), 1)
        self.quit()

    def test_esc_keeps_failed_input_and_new_draft_separate(self):
        self.waiting()
        self.key("NEW_WORK_DRAFT", "NEW_WORK_DRAFT")
        self.key(ESC, "已请求停止")
        self.server.release.set()
        self.assertIn("NEW_WORK_DRAFT", self.snapshot())
        self.key(CTRL_R, "输入历史")
        self.key("\r", "WAIT_FIRST")
        self.key(CTRL_Z, "NEW_WORK_DRAFT")
        self.assertEqual(len(self.requests), 1)
        self.quit()

    def test_rejection_pauses_queue_and_preserves_both_drafts(self):
        self.send("FAIL_FIRST", "管家正在回复")
        self.key("WORK_WAITING\t", "排队中 1")
        self.key("WORK_DRAFT", "WORK_DRAFT")
        self.server.release.set()
        self.expect("已暂停")
        self.assertIn("WORK_WAITING", self.snapshot())
        self.assertIn("WORK_DRAFT", self.snapshot())
        self.key(CTRL_R, "输入历史")
        self.key("\r", "FAIL_FIRST")
        self.key(CTRL_Z, "WORK_DRAFT")
        self.assertEqual(len(self.requests), 1)
        self.quit()

    def test_empty_draft_is_restored_on_stop(self):
        self.waiting()
        self.key(ESC, "已请求停止")
        self.server.release.set()
        self.key("_RETRY", "WAIT_FIRST_RETRY")
        self.assertEqual(len(self.requests), 1)
        self.quit()

    def test_current_chat_search_and_stash_do_not_leak_to_team_design(self):
        self.send("PERSONAL_QUERY", "第1次答复完成")
        # The final text can paint before the completed turn reaches history.
        if "Enter 发送" not in self.snapshot():
            self.expect("Enter 发送")
        self.key("PERSONAL_NOTE", "PERSONAL_NOTE")
        self.key(CTRL_S, "取回暂存")
        self.key("ALTERNATE", "ALTERNATE")
        self.key(CTRL_R, "输入历史  ·  当前对话")
        self.key("no-results", "没有匹配项")
        self.key(ESC, "ALTERNATE")
        self.key(CTRL_R, "输入历史")
        self.point("PERSONAL_QUERY", "PERSONAL_QUERY", index=-1)
        self.assertNotIn("输入历史", self.snapshot())
        self.key(CTRL_Z, "ALTERNATE")
        self.key("\x0e", "设计新团队")
        self.key(CTRL_R, "还没有输入历史")
        for text in ("PERSONAL_NOTE", "ALTERNATE", "PERSONAL_QUERY"):
            self.assertNotIn(text, self.snapshot())
        self.key(HOME, "ALTERNATE")
        self.point("取回暂存", "PERSONAL_NOTE")
        self.assertEqual(len(self.requests), 1)
        self.quit()


if __name__ == "__main__":
    unittest.main()

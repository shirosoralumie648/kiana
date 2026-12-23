#!/usr/bin/env python3
"""Exercise the Work navigation layer against the real desk and local model."""
import unittest

import test_work_team_tui as work


class Navigation(unittest.TestCase):
    setUp = work.Desk.setUp
    start = work.Desk.start
    size = work.Desk.size
    terminate = work.Desk.terminate
    press = work.Desk.press
    expect = work.Desk.expect
    key = work.Desk.key
    create_team = work.Desk.create_team

    def test_help_paging_clamps_at_both_ends(self):
        self.key("\x1b[19~", "输入搜索")
        self.key("\x1b[F", "kiana work --classic")
        self.press("\x1b[6~")
        self.key("\x1b[5~", "Ctrl+G")
        self.key("\x1b[F", "kiana work --classic")
        self.key("\x1b[H", "打开帮助")
        self.key("跳到", "跳到等你处理的第一件事")
        self.key("\x1b", "和管家聊聊")
        self.assertFalse(self.requests)

    def test_alt_sections_ctrl_x_and_legacy_function_keys(self):
        # Send complete legacy Alt sequences, as a normal terminal does.
        self.key("\x1b2", "暂无进行中的工作")
        self.key("\x1b3", "产品研发组")
        self.key("\x1b1", "和管家聊聊")
        self.key("\x18", "暂无进行中的工作")
        self.key("\x18", "产品研发组")
        self.key("\x18", "和管家聊聊")
        # Existing function-key shortcuts remain valid even without top labels.
        self.key("\x1bOQ", "暂无进行中的工作")
        self.key("\x1b[17~", "连接第一个项目")
        self.key("\x1b[18~", "产品研发组")
        self.key("\x1bOP", "和管家聊聊")
        self.assertFalse(self.requests)

    def test_ctrl_g_opens_conversations_and_selects_member(self):
        self.create_team()
        self.key("\x1bOP", "和管家聊聊")
        opened = self.key("\x07", "对话列表")
        self.assertIn("管家和成员", opened)
        self.key("交互设计师", "交互设计师")
        self.key("\r", "单聊只讨论问题")
        self.key("\x1b1", "和管家聊聊")
        self.assertFalse(self.requests)

    def test_home_shortcuts_support_keyboard_and_direct_text(self):
        self.key("\x1b[B", "Esc 取消")
        self.key("\x1b[B", "按交付组队")
        self.key("\r", "按交付组队")
        self.key("\x1b", "和管家聊聊")
        self.key("\x1b[B", "Esc 取消")
        self.key("继续聊天", "继续聊天")
        self.key("\x15", "和管家聊聊")
        self.assertFalse(self.requests)
        self.key("\x1b[B", "Esc 取消")
        self.key("\r", "产品研发组")
        self.key("\r", "创建产品研发组")
        self.key("\r", "2 项可并行")
        self.assertFalse(self.requests)

    def test_palette_and_find_select_without_creating_or_submitting(self):
        self.key("保留我的草稿", "保留我的草稿")
        self.key("\x10", "/pmp")
        self.key("团队和模板", "/teams")
        self.key("\r", "产品研发组")
        self.key("\x06", "搜索标题")
        self.key("不匹配", "没有匹配项")
        self.key("\x15", "产品研发组")
        self.key("内容工作室", "选题到定稿")
        selected = self.key("\r", "Enter 选择")
        self.assertIn("内容工作室", selected)
        self.assertIn("选题到定稿", selected)
        self.assertNotIn("Enter 定位", selected)
        self.key("\r", "创建内容工作室")
        self.key("\x1b", "我的团队")
        self.key("\x1bOP", "保留我的草稿")
        self.assertFalse(self.requests)

    def test_mention_only_completes_then_opens_exact_recipient(self):
        self.create_team()
        self.key("\x1bOP", "和管家聊聊")
        self.key("@交互", "@产品研发组/交互设计师")
        completed = self.key("\t", "@产品研发组/交互设计师")
        self.assertNotIn("Tab 补全收件人", completed)
        self.key("\r", "单聊只讨论问题")
        self.assertFalse(self.requests)

    def test_focus_jumps_to_review_and_does_not_accept(self):
        self.create_team()
        self.key("r", "本次目标")
        self.key("\r", "任务已入队")
        self.expect("3/4 步已完成")
        self.key("\x1bOP", "等你验收")
        self.key("留下草稿", "留下草稿")
        self.key("\x07", "对话列表")
        self.key("\x1b", "留下草稿")
        task = self.key("\x1b[20~", "Y 确认")
        self.assertIn("汇总与验收", task)
        self.assertIn("3/4 步已完成", task)
        self.key("\x1b", "留下草稿")
        self.key("\x1b[20~", "Y 确认")
        self.assertEqual(len(self.requests), 4)

    def test_oversized_paste_leaves_the_private_draft_unsent(self):
        self.key("旧草稿", "旧草稿")
        self.key("\x1b[200~" + "a" * 65536 + "\x1b[201~\r", "超过 64 KiB")
        self.key("补充", "旧草稿补充")
        self.assertFalse(self.requests)

    def test_private_message_limit_keeps_a_multibyte_draft_editable(self):
        self.key("\x1b[200~" + "测" * 5462 + "草稿结尾\x1b[201~\r", "管家单条消息限 16 KiB")
        self.key("。", "草稿结尾。")
        self.assertFalse(self.requests)
        self.key("\x15", "和管家聊聊")
        self.key("短消息", "短消息")
        self.key("\r", "已收到管家消息")
        self.assertEqual(len(self.requests), 1)
        self.assertNotIn("草稿结尾", str(self.requests[0]))

    def test_line_feed_is_a_newline_in_work(self):
        self.key("第一行", "第一行")
        self.key("\n", "第一行")
        self.key("第二行", "第二行")
        self.press("\x1b[A")
        self.key("。", "第一行。")
        self.assertFalse(self.requests)
        self.key("\r", "已收到管家消息")
        self.assertEqual(len(self.requests), 1)
        self.assertIn("第一行。\n第二行", str(self.requests[0]["messages"][-1]["content"]).replace("\\n", "\n"))


if __name__ == "__main__":
    unittest.main()

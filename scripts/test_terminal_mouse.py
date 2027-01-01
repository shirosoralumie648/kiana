#!/usr/bin/env python3
"""Point at actual terminal cells in the native Agent and Work screens."""
import json
import re
import time
import unicodedata
import unittest

import test_agent_tui as agent


def cells(text):
    return sum(0 if unicodedata.combining(c) else
               2 if unicodedata.east_asian_width(c) in ("F", "W") else 1 for c in text)


class Mouse(agent.Terminal):
    def rows(self):
        frame = self.output.rsplit(b"\x1b[?2026h", 1)[-1].split(b"\x1b[?2026l", 1)[0]
        chunks = re.split(r"\x1b\[(\d+);1H", frame.decode(errors="replace"))
        rows = {}
        for y, part in zip(chunks[1::2], chunks[2::2]):
            rows.setdefault(int(y), re.sub(r"\x1b\[[?0-9;>]*[A-Za-z~]", "", part))
        return rows

    def locate(self, label, index=0):
        rows = self.rows()
        found = [(cells(row[:m.start()]) + 1, y)
                 for y, row in rows.items() for m in re.finditer(re.escape(label), row)]
        self.assertTrue(found, f"{label!r} absent from " + "\n".join(rows.values()))
        return found[index]

    @staticmethod
    def report(x, y, button=0):
        prefix = f"\x1b[<{button};{x};{y}"
        return prefix + "M" + (prefix + "m" if button < 64 else "")

    def point(self, label, expect=None, *, index=0, dx=0, button=0):
        x, y = self.locate(label, index)
        self.press(self.report(x + dx, y, button))
        if expect is not None:
            return self.expect(expect, 5)
        return None

    def quit(self):
        super().quit()
        if b"\x1b[?1006h" in self.output:
            self.assertGreater(self.output.rfind(b"\x1b[?1006l"), self.output.rfind(b"\x1b[?1006h"))


class AgentMouse(Mouse):
    def test_agent_status_switches_and_tool_button_remain_visible(self):
        self.point("会话信息", "会话编号")
        self.point("工具输出", "已展开工具输出", index=-1)
        self.point("折叠工具", "已折叠工具输出", index=-1)
        self.point("命令", "选择对话模型", index=-1)
        self.point("↓", "2 / ", index=-1)
        self.point("↑", "1 / ", index=-1)
        self.point("Esc 返回", "会话编号", index=-1)
        self.assertFalse(self.requests)
        self.quit()

    def test_capture_button_placeholder_and_an_identical_draft(self):
        self.point("选字", "恢复点击", index=-1)
        self.key("\x1c", "鼠标已开启")
        self.point("查看命令", "选择对话模型")
        self.point("Esc 返回", "引用文件")
        self.point("引用文件", "README.md")
        self.point("Esc 返回", "描述任务")
        self.key("我写的 / 查看命令", "我写的 / 查看命令")
        self.point("查看命令", "我写的 / 查看命令")
        self.key("先", "我写的 / 先查看命令")
        self.assertFalse(self.requests)
        self.key("\x03", "描述任务")
        self.quit()

    def test_control_keeps_clicks_during_spinner_updates(self):
        self.send("SLOW_TURN", "正在等待第二段")
        x, y = self.locate("Esc 停止", -1)
        self.press(f"\x1b[<0;{x};{y}M")
        self.expect("Esc 停止")
        self.key(f"\x1b[<0;{x};{y}m", "本轮已停止")
        self.server.release.set()
        self.quit()

    def test_palette_model_files_and_draft(self):
        self.assertIn(b"\x1b[?1000h\x1b[?1006h", self.output)
        self.point("切换模型", "local-second")
        self.point("local-second", "Enter 确认切换")
        self.assertFalse(self.requests)
        self.point("确认切换", "已切换至")
        self.key("测试草稿", "测试草稿")
        self.point("命令", "选择对话模型", index=-1)
        self.point("选择对话模型", "local-second")
        self.point("返回", "测试草稿", index=-1)
        self.point("Ctrl+T 文件", "README.md")
        self.point("README.md", "@README.md")
        self.assertFalse(self.requests)
        self.point("发送", "确认完成", index=-1)
        self.assertEqual(self.requests[0]["model"], "local-second")
        self.assertIn("测试草稿 @README.md", json.dumps(self.requests[0], ensure_ascii=False))
        self.quit()

    def test_click_edits_chinese_after_wrap_and_resize(self):
        self.key("\x1b[200~甲乙\n第二行\x1b[201~", "第二行")
        self.point("乙", "甲乙", dx=1)
        self.key("好", "甲好乙")
        self.size(15, 44)
        self.expect("第二行")
        self.point("行", "第二行", index=0)
        self.key("个", "第二个行")
        self.point("发送", "确认完成", index=-1)
        self.assertIn("甲好乙\\n第二个行", json.dumps(self.requests[0], ensure_ascii=False))
        self.quit()

    def test_drag_right_button_toggle_and_keyboard(self):
        x, y = self.locate("切换模型")
        self.press(f"\x1b[<0;{x};{y}M\x1b[<0;{x+2};{y}m" + self.report(x, y, 2))
        view = self.key("\x1c", "恢复点击")
        self.assertNotIn("local-second", view)
        self.assertIn(b"\x1b[?1006l\x1b[?1000l", self.output)
        self.press(self.report(x, y))
        self.key("保留", "保留")
        self.key("\x1c", "鼠标已开启")
        self.point("切换模型", "local-second")
        self.key("\x1b", "保留")
        self.key("\x15", "描述任务")
        self.quit()


class WorkMouse(Mouse):
    args = ["work"]

    def test_header_targets_open_sections_and_project(self):
        self.point("Alt+2 进行中", "暂无进行中的工作")
        self.point("项目", "连接第一个项目")
        self.point("Alt+3 团队", "产品研发组")
        self.point("Alt+1 管家", "和管家聊聊")
        self.assertFalse(self.requests)
        self.quit()

    def test_home_team_tabs_preview_and_member(self):
        self.point("使用团队模板", "产品研发组")
        self.point("内容工作室", "选题到定稿")
        self.point("＋ 内容工作室", "创建内容工作室")
        self.point("放弃", "我的团队")
        self.point("Alt+1 管家", "私人管家")
        self.point("产品研发组", "创建产品研发组")
        self.point("保存", "2 项可并行", index=-1)
        self.point("Alt+1 管家", "交互设计师")
        self.point("交互设计师", "单聊只讨论问题")
        self.point("Esc", "和管家聊聊", index=-1)
        self.key("@交互", "@产品研发组/交互设计师")
        self.point("@产品研发组/交互设计师", "Enter 发送")
        self.assertFalse(self.requests)
        self.quit()

    def test_pm_and_search_preserve_draft(self):
        self.point("按交付组队", "按交付组队")
        self.point("Esc", "和管家聊聊", index=-1)
        self.key("保留草稿", "保留草稿")
        self.point("Ctrl+P", "/pmp")
        self.key("团队和模板", "/teams")
        self.point("/teams", "产品研发组")
        self.point("查找", "搜索标题")
        self.key("内容工作室", "选题到定稿")
        self.point("＋ 内容工作室", "Enter 选择")
        self.point("Alt+1 管家", "保留草稿")
        self.assertFalse(self.requests)
        self.quit()

    def test_preview_scroll_does_not_change_selection(self):
        self.size(17, 90)
        self.expect("和管家聊聊")
        self.point("使用团队模板", "产品研发组")
        self.point("产品研发组", "技术负责人", index=-1, button=65)
        self.assertIn("1 / 4", self.rows()[4])
        self.point("＋ 产品研发组", "2 / 4", button=65)
        self.assertIn("选题", "\n".join(self.rows().values()))
        self.assertFalse(self.requests)
        self.quit()

    def test_click_task_followup_separates_inspection_and_acceptance(self):
        self.server.RequestHandlerClass = agent.work.Stub
        self.point("产品研发组", "创建产品研发组")
        self.point("Ctrl+S", "2 项可并行")
        self.point("R 运行", "本次目标", index=-1)
        self.point("Ctrl+S", "任务已入队")
        self.expect("3/4 步已完成")
        self.point("Alt+1 管家", "等你验收")
        self.point("等你验收", "Y 确认")
        self.assertIn("3/4 步已完成", "\n".join(self.rows().values()))
        self.point("Y 确认", "确认当前版本", index=-1)
        self.point("Ctrl+S", "4/4 步已完成")
        self.assertEqual(len(self.requests), 4)
        self.quit()

    def test_choose_mention_then_keep_draft_through_tabs(self):
        self.point("选字", "恢复点击", index=-1)
        self.key("\x1c", "鼠标已开启")
        self.point("@成员名", "@管家")
        self.point("@管家", "Enter 发送")
        self.key("你好", "@管家 你好")
        self.point("项目", "连接第一个项目")
        self.point("Alt+1 管家", "@管家 你好")
        self.assertFalse(self.requests)
        self.quit()

    def test_wheel_in_lists_and_help(self):
        self.point("Alt+3 团队", "产品研发组")
        self.point("＋ 产品研发组", "2 / 4", button=65)
        self.point("＋ 内容工作室", "1 / 4", button=64)
        self.point("Alt+1 管家", "和管家聊聊")
        self.point("帮助", "输入搜索", index=-1)
        self.point("输入搜索", "打开帮助", button=65)
        self.point("输入搜索", "通用", button=64)
        self.key("\x1b", "和管家聊聊")
        self.assertFalse(self.requests)
        self.quit()

    def test_form_field_and_cancel_stay_available_at_40_columns(self):
        self.size(20, 40)
        self.expect("和管家聊聊")
        self.point("手动分工", "负责人")
        self.point("交付目标", "输入交付目标")
        self.assertIn("Esc 取消", self.rows()[20])
        self.point("Esc 取消", "手动分工", index=-1)
        self.point("项目", "连接第一个项目")
        self.assertFalse(self.requests)
        self.quit()

    def test_narrow_keyboard_and_modal_isolation(self):
        self.size(18, 54)
        self.expect("和管家聊聊")
        self.point("进行中", "暂无进行中的工作")
        self.point("产物", "产物按交付版本归档")
        self.key("\x1bOP", "使用团队模板")
        self.point("手动分工", "负责人")
        self.point("进行中")
        self.point("放弃", "使用团队模板", index=-1)
        self.assertFalse(self.requests)
        self.quit()


class WorkDispatchMouse(Mouse):
    args = ["work"]
    setup_site = agent.work.Desk.setup_site
    site_cli = agent.work.Desk.site_cli
    tickets = agent.work.Desk.tickets
    linked_desk = agent.work.Desk.linked_desk

    def test_card_and_system_report_buttons(self):
        self.server.RequestHandlerClass = agent.work.Stub
        self.linked_desk()
        self.assertEqual(self.tickets(), [])
        self.point("Enter 开始")
        self.expect("系统 · gallery · 已通过验收", 45)
        before = len(self.requests)
        self.point("返工…", "返工要求")
        self.key("\x1b", "工单详情")
        self.key("\x1bOP", "系统 · gallery · 已通过验收")
        self.point("收下", "已标为已读")
        row, = self.tickets()
        self.assertTrue(row["activity"]["reports"][0]["read"])
        self.assertEqual(row["state"], "accepted")
        self.assertEqual(len(self.requests), before)
        self.quit()


class ApprovalMouse(Mouse):
    args = ["--app", "agent", "--permission-mode", "default"]

    def test_select_twice_does_not_authorize_then_confirm_once(self):
        self.send("CHECK_WRITE", "APPROVAL_SENTINEL")
        self.point("仅允许这一次", "仅允许这一次")
        self.point("仅允许这一次")
        time.sleep(0.15)
        self.assertFalse((self.project / "approval.txt").exists())
        self.point("Enter 确认", "已收到工具结果", index=-1)
        self.assertEqual((self.project / "approval.txt").read_text(), "APPROVAL_SENTINEL")
        self.quit()

    def test_wheel_must_repaint_before_confirmation_can_click(self):
        self.send("CHECK_WRITE", "APPROVAL_SENTINEL")
        wheel = self.report(*self.locate("仅允许这一次"), 64)
        confirm = self.report(*self.locate("Enter 确认", -1))
        self.key(wheel + confirm, "仅允许这一次")
        self.assertFalse((self.project / "approval.txt").exists())
        self.point("拒绝", "仅允许这一次", index=0)
        view = self.point("Enter 确认", "本轮已停止", index=-1)
        if "描述任务" not in view:
            self.expect("描述任务")
        self.assertFalse((self.project / "approval.txt").exists())
        self.assertEqual(len(self.requests), 1)
        self.quit()

    def test_resize_cancels_held_press_and_hides_confirmation(self):
        self.send("CHECK_WRITE", "APPROVAL_SENTINEL")
        self.point("仅允许这一次", "仅允许这一次")
        x, y = self.locate("Enter 确认", -1)
        self.press(f"\x1b[<0;{x};{y}M")
        self.size(7, 22)
        self.expect("放大终端")
        self.press(f"\x1b[<0;{x};{y}m")
        self.press(self.report(x, y))
        view = self.point("取消", "本轮已停止")
        self.assertIn("描述任务", view)
        self.assertFalse((self.project / "approval.txt").exists())
        self.assertEqual(len(self.requests), 1)
        self.quit()


class InlineMouse(Mouse):
    screen_mode = "regular"

    def test_wheel_menu_edit_plan_and_scroll_transcript(self):
        self.point("Ctrl+P", "选择对话模型")
        self.point("选择对话模型", "2 / ", button=65)
        self.point("编辑计划正文", "Ctrl+S 保存")
        self.key("先验收", "先验收")
        self.point("验", "先验收")
        self.key("做", "先做验收")
        self.point("保存", "计划已保存")
        self.size(14, 80)
        self.expect("计划已保存")
        self.send("/help", "输入搜索")
        self.key("copy", "/copy")
        self.key("\x1b", "计划已保存")
        self.assertFalse(self.requests)
        self.quit()


class DisabledMouse(Mouse):
    env_changes = {"KIANA_TUI_MOUSE": "0", "NO_COLOR": "1"}

    def test_opt_out_and_explicit_opt_in(self):
        self.assertNotIn(b"\x1b[?1006h", self.output)
        self.point("切换模型")
        self.key("测试", "测试")
        self.key("\x1c", "鼠标已开启")
        self.point("切换模型", "local-second")
        self.point("Esc", "测试", index=-1)
        self.key("\x15", "描述任务")
        self.quit()


if __name__ == "__main__":
    unittest.main()

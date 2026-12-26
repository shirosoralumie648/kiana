#!/usr/bin/env python3
"""Exercise native slash-command routing, settings and confirmation in a private PTY."""
import json
import time
import unittest

from test_terminal_mouse import Mouse, cells

ESC = "\x1b"
DOWN = ESC + "[B"
RIGHT = ESC + "[C"


class NativeCommands(Mouse):
    width, height = 80, 24

    def prefs(self):
        return json.loads((self.root / "agent/settings.json").read_text())

    def test_help_is_a_searchable_overlay(self):
        for key in ("/help\r", "?", "\x1bOP", "/hotkeys\r"):
            self.key(key, "输入搜索")
            self.key("copy", "/copy")
            self.assertTrue(all(cells(row) <= 80 for row in self.rows().values()))
            view = self.key(ESC, "描述任务")
            self.assertNotIn("输入搜索", view)
        self.assertFalse(self.requests)
        self.quit()

    def test_completion_consumes_enter_and_tab_before_send(self):
        (self.project / "main.py").write_text("PRIVATE_BODY")
        for key in ("\r", "\t", RIGHT):
            self.key("看看 @ma", "main.py")
            self.key(key, "看看 @main.py ")
            self.assertFalse(self.requests)
            self.key("\x03", "描述任务")
        self.key("\x14", "项目文件")
        self.key(ESC, "描述任务")
        self.quit()

    def test_settings_immediate_permission_and_persistence(self):
        self.send("/settings", "默认档位")
        self.key(DOWN * 2 + RIGHT, "改文件不问")
        self.assertTrue(all(cells(row) <= 80 for row in self.rows().values()))
        self.key(DOWN + RIGHT, "展开")
        self.key(DOWN + RIGHT, "按轮分组")
        self.key(DOWN + RIGHT, "桌面提醒")
        self.key(ESC, "描述任务")
        self.assertEqual(self.prefs()["permissions"]["mode"], "accept-edits")
        self.assertEqual(self.prefs()["ui"]["thinking"], "expanded")
        self.assertEqual(self.prefs()["ui"]["tools"], "grouped")
        self.assertEqual(self.prefs()["ui"]["notify"], "osc9")
        self.send("/new", "已新建会话")
        self.send("/permissions report", "requestedMode")
        self.key("\x1b[5~", "mode: accept-edits")
        self.assertFalse(self.requests)
        self.quit()

    def test_theme_cancel_and_save_change_actual_colors(self):
        self.send("/theme", "预览")
        self.key("light", "light")
        self.assertNotIn("theme", self.prefs())
        self.key(ESC, "描述任务")
        previous = self.output.rsplit(b"\x1b[?2026h", 1)[-1]
        self.send("/theme light", "已保存主题")
        self.assertEqual(self.prefs()["theme"], "light")
        current = self.output.rsplit(b"\x1b[?2026h", 1)[-1]
        self.assertIn(b"[48;5;", current)
        self.assertNotEqual(previous.split(b"[48;5;", 1)[1].split(b"m", 1)[0],
                            current.split(b"[48;5;", 1)[1].split(b"m", 1)[0])
        self.send("/theme dark", "已保存主题")
        self.assertEqual(self.prefs()["theme"], "dark")
        self.quit()

    def test_reload_changes_settings_and_new_skill_without_restart(self):
        path = self.root / "agent/settings.json"
        path.write_text(json.dumps(dict(self.prefs(), fastModel="fixture/local-second")))
        skill = self.root / "agent/skills/live-check"
        skill.mkdir(parents=True)
        (skill / "SKILL.md").write_text(
            "---\nname: live-check\ndescription: Check after reload\n---\n\nAFTER_RELOAD\n"
        )
        self.send("/reload", "已重载设置")
        self.send("/skills", "live-check")
        self.key(ESC, "描述任务")
        self.send("/fast on", "快速模型已开启")
        result = self.send("使用快速模型", "确认完成")
        if "Esc 停止" in result:
            self.expect("描述任务")
        self.assertEqual(self.requests[-1]["model"], "local-second")
        self.send("/fast off", "快速模型已关闭")
        self.send("恢复", "恢复")
        deadline = time.monotonic() + 5
        while len(self.requests) < 2 and time.monotonic() < deadline:
            time.sleep(.03)
        self.assertEqual(len(self.requests), 2)
        self.assertEqual(self.requests[-1]["model"], "local-test")
        self.quit()

    def test_local_panels_and_settings_commands(self):
        self.send("/config set ui.tools detailed", "已保存")
        self.send("/config get ui.tools", "detailed")
        self.send("/autocompact off", "自动压缩已关闭")
        self.send("/autocompact on", "自动压缩已开启")
        self.send("/hooks", "切换总开关")
        self.key(ESC, "描述任务")
        self.send("/scoped-models", "本会话模型范围")
        self.key(ESC, "描述任务")
        self.send("/bug hello", "问题报告草稿")
        self.send("/doctor --help", "Exit code")
        self.key("\x1b[5~", "kiana doctor")
        self.assertFalse(self.requests)
        self.quit()


if __name__ == "__main__":
    unittest.main()

#!/usr/bin/env python3
"""Exercise the native Agent settings through real keyboard and mouse input."""
import json
import unittest

import test_model_catalog as catalog
import test_terminal_mouse as mouse


BACK_TAB = "\x1b[Z"
DOWN = "\x1b[B"
RIGHT = "\x1b[C"
LEFT = "\x1b[D"


class Permissions(mouse.Mouse):
    def start(self):
        self.settings = self.root / "agent" / "settings.json"
        self.original = json.loads(self.settings.read_text())
        self.original["settingsVersion"] = 1
        self.original["permissions"] = {"mode": "workspace", "deny": ["Bash(no-such-tool)"]}
        self.settings.write_text(json.dumps(self.original))
        super().start()

    def mode(self, expected):
        self.assertIn(expected, self.rows()[self.height])

    def test_cycle_is_session_only_and_preserves_the_composer(self):
        self.mode("工作区权限")
        self.key("未发送的草稿", "未发送的草稿")
        for name in ("自动编辑", "只读", "默认权限", "工作区权限") * 2:
            self.key(BACK_TAB, "已切到" + name)
            self.mode(name)
            self.assertIn("未发送的草稿", "".join(self.rows().values()))
        self.assertEqual(json.loads(self.settings.read_text()), self.original)
        self.assertFalse(self.requests)
        self.key("\x15", "描述任务")
        self.quit()

    def test_switch_while_streaming_blocks_the_next_real_write(self):
        self.send("DELAY_WRITE", "正在核对写入")
        self.key(BACK_TAB, "已切到自动编辑")
        self.key(BACK_TAB, "已切到只读")
        self.mode("只读")
        self.server.release.set()
        self.expect("已收到工具结果", 25)
        self.assertFalse((self.project / "delayed.txt").exists())
        tool = next(m for m in self.requests[-1]["messages"] if m["role"] == "tool")
        self.assertIn("read-only", json.dumps(tool))
        self.quit()

    def test_picker_and_shortcut_both_respect_planning(self):
        self.send("/plan", "计划模式已开启")
        warning = "计划模式中为只读，用 /plan approve 或 /plan off 退出"
        self.key(BACK_TAB, warning)
        self.mode("只读")
        self.send("/permissions", "跳过权限检查")
        self.key(DOWN, "默认权限")
        self.key("\t", "● 设为默认")
        self.key("\r", warning)
        self.mode("只读")
        self.key("\x1b", "描述任务")
        self.send("/plan off", "退出计划")
        self.mode("工作区权限")
        self.assertEqual(json.loads(self.settings.read_text()), self.original)
        self.quit()

    def test_save_user_permission_preserves_rules_and_survives_relaunch(self):
        self.point("工作区权限", "跳过权限检查", index=-1)
        self.assertIn("✓ 当前", "".join(self.rows().values()))
        self.point("设为默认", "● 设为默认")
        self.point("自动编辑", "已设为默认")
        self.mode("自动编辑")
        self.quit()
        expected = dict(self.original["permissions"], mode="accept-edits")
        self.assertEqual(json.loads(self.settings.read_text())["permissions"], expected)
        self.launch_agent()
        self.mode("自动编辑")
        report = self.send("/permissions report", "requestedMode")
        # #287 added network lines to the report; the top rules now scroll off
        # the feed at this terminal height, so page up to assert them.
        report += self.key("\x1b[5~", "mode: accept-edits")
        self.assertIn("mode: accept-edits", report)
        self.assertIn("exact:no-such-tool", report)
        self.send("/permissions", "查看或切换权限")
        self.key(DOWN, "只读")
        self.key("\r", "已切到只读")
        self.assertEqual(json.loads(self.settings.read_text())["permissions"], expected)
        self.quit()

    def test_bypass_requires_a_separate_explicit_confirmation(self):
        self.send("/permissions", "跳过权限检查")
        self.point("跳过权限检查", "将放行所有工具调用")
        self.assertNotIn("已切到跳过权限检查", "".join(self.rows().values()))
        self.key("\r\x1b", "已取消")
        self.mode("工作区权限")
        self.key("\r", "Y 确认跳过")
        self.point("Y 确认跳过", "已切到跳过权限检查")
        self.mode("跳过权限检查")
        self.key(BACK_TAB, "已切到工作区权限")
        self.mode("工作区权限")
        self.assertEqual(json.loads(self.settings.read_text()), self.original)
        self.assertFalse(self.requests)
        self.quit()

    def test_cannot_confirm_a_warning_that_does_not_fit(self):
        self.send("/permissions", "跳过权限检查")
        self.key("\t", "● 设为默认")
        self.point("跳过权限检查", "Y 确认跳过")
        self.size(5, 26)
        self.expect("请放大终端")
        # A hidden confirm key must be ignored. The following cancel must
        # still reach the warning, not a new composer.
        self.key("yn", "已取消")
        self.assertEqual(json.loads(self.settings.read_text()), self.original)
        self.size(self.height, self.width)
        self.expect("跳过权限检查")
        self.mode("工作区权限")
        self.key("\x1b", "描述任务")
        self.quit()

    def test_bypass_default_is_not_written_until_deliberate_confirmation(self):
        self.send("/permissions", "跳过权限检查")
        self.key("\t", "● 设为默认")
        self.point("跳过权限检查", "新会话也会使用这一默认权限")
        self.assertEqual(json.loads(self.settings.read_text()), self.original)
        self.key("y", "已设为默认")
        self.mode("跳过权限检查")
        self.assertEqual(json.loads(self.settings.read_text())["permissions"]["mode"], "bypass")
        self.quit()
        self.launch_agent()
        self.mode("跳过权限检查")
        self.assertFalse(self.requests)
        self.quit()

    def test_top_level_policy_disables_the_bypass_row(self):
        self.quit()
        self.original["disableBypassPermissionsMode"] = True
        self.settings.write_text(json.dumps(self.original))
        self.launch_agent()
        self.send("/permissions", "已禁用 · disableBypassPermissionsMode")
        self.point("跳过权限检查", "已禁用")
        self.mode("工作区权限")
        self.key("\x1b", "描述任务")
        self.quit()

    def test_bypass_disabled_cannot_be_confirmed_or_saved(self):
        self.quit()
        self.original["permissions"]["disableBypassPermissionsMode"] = True
        self.settings.write_text(json.dumps(self.original))
        self.launch_agent()
        self.send("/permissions", "已禁用 · disableBypassPermissionsMode")
        self.key("\t", "● 设为默认")
        self.point("跳过权限检查", "已禁用")
        self.mode("工作区权限")
        self.assertNotIn("确认跳过", "".join(self.rows().values()))
        self.key("\x1b", "描述任务")
        self.assertEqual(json.loads(self.settings.read_text()), self.original)
        self.quit()

    def test_save_conflict_does_not_change_the_session_or_overwrite_rules(self):
        self.send("/permissions", "跳过权限检查")
        self.key(DOWN, "自动编辑")
        self.key("\t", "● 设为默认")
        changed = dict(self.original, permissions={"mode": "workspace", "deny": ["Bash(other)"]})
        self.settings.write_text(json.dumps(changed))
        self.key("\r", "未能保存默认权限")
        self.mode("工作区权限")
        self.assertEqual(json.loads(self.settings.read_text()), changed)
        self.key("\x1b", "描述任务")
        self.quit()


class Sandbox(mouse.Mouse):
    height = 42
    args = ["--app", "agent", "--sandbox", "read-only"]

    def test_session_retains_explicit_sandbox_and_report_shortcut(self):
        self.key(BACK_TAB, "已切到自动编辑")
        self.point("自动编辑", "Ctrl+O 权限与沙箱报告", index=-1)
        view = self.key("\x0f", "requestedMode: read-only")
        self.assertIn("mode: accept-edits", view)
        self.assertIn("requestedBackend", view)
        self.assertFalse(self.requests)
        self.quit()

    def test_help_lists_agent_shortcuts(self):
        view = self.send("/help", "输入搜索")
        self.assertIn("Shift+Tab", view)
        self.assertIn("切换权限档位", view)
        self.key("permissions", "查看或设置权限")
        self.key("\x1b", "描述任务")
        self.assertFalse(self.requests)
        self.quit()


class Models(catalog.Online):
    def test_available_models_and_unconfigured_catalog_entry(self):
        self.size(24, 80)
        self.send("/model", "显示全部")
        view = "\n".join(self.rows().values())
        self.assertIn("1 / 2", view)
        self.assertNotIn("未配置", view)
        self.assertNotIn("amazon-bedrock", view)
        self.key("\x1b[F", "› high")
        self.key("\x1b[H", "› off")
        self.key("all", "未配置")
        self.key("amazon-bedrock", "未配置 · amazon-bedrock")
        self.key("\r", "请用 /model add 添加上游")
        self.key("\x1b", "描述任务")
        self.assertIn("fresh-a", "\n".join(self.rows().values()))
        self.assertFalse(self.requests)
        self.quit()


    def test_narrow_model_picker_keeps_scope_and_confirm_clickable(self):
        self.size(19, 25)
        self.send("/effort", "‹")
        self.point("›", "‹high›", index=-2)
        self.point("设为默认", "● 设为默认")
        for row in self.rows().values():
            if "仅本会话" in row or "Enter" in row:
                self.assertNotIn("…", row)
        self.point("Enter", "已切换至", index=-1)
        self.quit()
        settings = json.loads((self.root / "agent" / "settings.json").read_text())
        self.assertEqual(settings["modelThinkingLevels"]["fixture/fresh-a"], "high")
        self.assertFalse(self.requests)

    def test_cancel_model_quote_keeps_original_model_and_preferences(self):
        settings = self.root / "agent" / "settings.json"
        before = settings.read_bytes() if settings.exists() else None
        self.send("/model", "fresh-b")
        self.key(DOWN, "2 / 2")
        self.key("\t", "● 设为默认")
        self.key("\r", "Enter 确认切换")
        self.assertFalse(self.requests)
        self.assertEqual(settings.read_bytes() if settings.exists() else None, before)
        self.key("\x1b", "已取消切换")
        self.key("\x1b", "描述任务")
        self.assertIn("fresh-a", self.rows()[34])
        self.assertEqual(settings.read_bytes() if settings.exists() else None, before)
        self.assertFalse(self.requests)
        self.quit()

    def test_non_reasoning_default_sends_no_effort_after_restart(self):
        self.send("/model", "fresh-b")
        self.key(DOWN, "2 / 2")
        self.key("\t", "● 设为默认")
        self.key("\r", "Enter 确认切换")
        self.key("\r", "已设为默认")
        self.quit()
        self.launch()
        self.assertIn("fresh-b", self.rows()[34])
        self.send("验证不支持推理的模型", "CATALOG-REPLY-1")
        self.assertNotIn("reasoning_effort", self.requests[-1])
        self.assertEqual(self.requests[-1]["model"], "fresh-b")
        self.quit()

    def test_supported_levels_cancel_and_an_unreasoned_model(self):
        path = self.root / "agent" / "settings.json"
        before = path.read_bytes()
        self.send("/model", "fresh-b")
        row = next(s for s in self.rows().values() if "档位  off" in s)
        self.assertIn("off", row)
        self.assertIn("high", row)
        self.assertNotIn("medium", row)
        self.assertNotIn("low", row)
        self.key(RIGHT, "› 思考强度")
        self.key("\t", "● 设为默认")
        self.key(DOWN, "2 / 2")
        self.assertIn("这个模型不支持调整思考强度", "".join(self.rows().values()))
        self.assertFalse(any("←→ 强度" in s for s in self.rows().values()))
        self.key("\x1b", "描述任务")
        self.assertEqual(path.read_bytes(), before)
        self.assertIn("fresh-a", self.rows()[34])
        self.send("/effort", "› 思考强度")
        self.point("high", "› high")
        self.key("\r", "推理强度 high")
        self.assertEqual(path.read_bytes(), before)
        self.assertIn("思考 高", self.rows()[34])
        self.point("思考 高", "› 思考强度", index=-1)
        self.key("\x1b", "描述任务")
        self.assertFalse(self.requests)
        self.quit()

    def test_refresh_does_not_move_a_pending_default_to_a_different_model(self):
        path = self.root / "agent" / "settings.json"
        before = path.read_bytes()
        self.send("/model", "fresh-b")
        self.key(DOWN, "2 / 2")
        self.key("\t", "● 设为默认")
        self.server.models.pop()
        self.key("\x12", "所选模型或强度已不可用")
        self.assertIn("● 仅本会话", "".join(self.rows().values()))
        self.key("\r", "仅本会话")
        self.assertEqual(path.read_bytes(), before)
        self.assertFalse(self.requests)
        self.quit()

    def test_refresh_preserves_pending_effort_for_the_same_model(self):
        self.send("/model", "fresh-b")
        self.point("high", "› high")
        self.key("\t", "● 设为默认")
        self.server.models.insert(0, {"id": "fresh-c", "context_length": 128000})
        self.key("\x12", "fresh-c")
        view = "".join(self.rows().values())
        self.assertIn("› high", view)
        self.assertIn("● 设为默认", view)
        self.key("\x1b", "描述任务")
        self.assertFalse(self.requests)
        self.quit()

    def test_model_and_effort_are_saved_together_and_used_on_restart(self):
        self.send("/model fixture/fresh-b", "Enter 确认切换")
        self.key("\r", "已切换至")
        self.send("/model", "fresh-a")
        self.point("fresh-a", "思考强度")
        self.point("high", "› high")
        self.point("设为默认", "● 设为默认")
        self.key("\r", "Enter 确认切换")
        self.key("\r", "已设为默认")
        self.quit()
        config = json.loads((self.root / "agent" / "settings.json").read_text())
        self.assertEqual(config["defaultProvider"], "fixture")
        self.assertEqual(config["defaultModel"], "fresh-a")
        self.assertEqual(config["modelThinkingLevels"]["fixture/fresh-a"], "high")
        self.launch()
        self.assertIn("fresh-a", self.rows()[34])
        self.assertIn("思考 高", self.rows()[34])
        self.send("验证实际发送的推理强度", "CATALOG-REPLY-1")
        self.assertEqual(self.requests[-1]["model"], "fresh-a")
        self.assertEqual(self.requests[-1]["reasoning_effort"], "high")
        self.quit()


if __name__ == "__main__":
    unittest.main()

#!/usr/bin/env python3
"""Exercise trust preview pagination and safe defaults with a local PTY."""
import json
import unittest

import test_agent_tui as agent

DOWN = "\x1b[B"


class TrustPreview(agent.Terminal):
    def launch_agent(self):
        (self.project / "AGENTS.md").write_text("第一行指令\n第二行指令\n第三行指令\n不展示的第四行\n")
        config = self.project / ".kiana"
        config.mkdir()
        args = [f"argument-{i:02}" for i in range(40)]
        # Ensure the last argument is not split across the 18-character display chunks.
        for size in range(18):
            trial = ["p" * size] + args
            command = '项目 MCP demo：node ' + ' '.join(json.dumps(arg) for arg in trial)
            if command.index("argument-39") % 18 <= 7:
                args = trial
                break
        (config / "mcp.json").write_text(json.dumps({"mcpServers": {"demo": {
            "command": "node", "args": args + ["--token", "hidden-test-credential"]
        }}}))
        super().launch_agent()

    def expect_startup(self):
        view = self.expect("信任这个文件夹")
        self.assertIn("第一行指令", view)
        self.assertIn("不信任", view)
        self.assertNotIn("navigate", view)
        self.assertNotIn("hidden-test-credential", view)

    def test_more_defaults_to_return_and_denial_stays_two_down(self):
        self.key(DOWN * 3 + "\r", "仅本次不信任")
        self.key("\r", "信任这个文件夹")
        self.key(DOWN * 2 + "\r", "Kiana Agent")
        self.send("测试未信任", "确认完成")
        self.assertNotIn("第一行指令", json.dumps(self.requests[0], ensure_ascii=False))
        self.quit()

    def test_paginated_details_reach_late_command_arguments(self):
        view = self.key(DOWN * 4 + "\r", "项目内容详情")
        self.assertIn("返回", view)
        self.assertNotIn("hidden-test-credential", view)
        found = "argument-39" in view
        for _ in range(40):
            if found:
                break
            self.assertIn("下一页", view, "detail ended before the final argument")
            view = self.key(DOWN + "\r", "项目内容详情")
            self.assertNotIn("hidden-test-credential", view)
            found = "argument-39" in view
        self.assertTrue(found, "the argument after the original 32-argument limit was not visible")
        # Return is always initially selected on each page.
        self.key("\r", "信任这个文件夹")
        self.key(DOWN * 2 + "\r", "Kiana Agent")
        self.quit()


if __name__ == "__main__":
    unittest.main()

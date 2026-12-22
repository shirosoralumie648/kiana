"""End-to-end checks against the real session, catalogue and terminal parser."""
import re
import test_agent_tui as agent


class ProjectChecks(agent.Terminal):
    width = 160
    height = 40

    def launch_agent(self):
        self.instruction = self.project / "AGENTS.md"
        self.instruction.write_text(
            'Do not execute examples.\n<!-- kiana-check {"path":"no-such-dir"} -->\n'
        )
        self.skill = self.project / ".kiana" / "skills" / "check-fixture" / "SKILL.md"
        self.skill.parent.mkdir(parents=True)
        self.original = (
            "---\nname: check-fixture\ndescription: inspect locally\n---\n"
            '<!-- kiana-tool {"tool":"read","inputs":{"path":"boolean"}} -->\n'
        )
        self.skill.write_text(self.original)
        self.other = self.project / ".kiana" / "skills" / "check-copy" / "SKILL.md"
        self.other.parent.mkdir()
        self.other.write_text(self.original.replace("check-fixture", "check-copy"))
        super().launch_agent()

    def expect_startup(self):
        self.expect("信任这个文件夹")

    def test_diagnostics_do_not_activate_skills_or_submit_turns(self):
        self.key("\x1b[B\r", "Kiana Agent")
        view = self.send("/context check", "已过期")
        self.assertIn("AGENTS.md:2", view)
        view = self.send("/skills check check-fixture", "参数类型变化")
        self.assertIn("SKILL.md:5", view)
        self.skill.write_text(self.original.replace('"boolean"', '"string"'))
        self.send("/skills check check-fixture", "已核对声明的字段")
        listed = self.send("/skills copies", "选择两项")
        keys = {name: key for key, name in re.findall(
            r"([a-f0-9]{16}) · (check-fixture|check-copy) ·", listed
        )}
        self.assertEqual(len(keys), 2, listed)
        pair = keys["check-fixture"] + " " + keys["check-copy"]
        self.send("/skills compare " + pair, "没有匹配的已确认基线")
        self.assertIn('"string"', self.skill.read_text())
        self.assertIn('"boolean"', self.other.read_text())
        self.assertFalse(self.requests)
        self.quit()

    def test_untrusted_project_cannot_use_diagnostics(self):
        self.key("\x1b[B" * 2 + "\r", "Kiana Agent")
        # Identical notices need not repaint twice. Dismiss each one with
        # a local, visibly different action before exercising the next route.
        for command in ("/context check", "/skills check check-fixture", "/skills copies"):
            self.send(command, "空闲的本地受信项目")
            self.send("/status", "会话编号")
        self.assertFalse(self.requests)
        self.quit()

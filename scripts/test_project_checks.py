"""End-to-end checks against the real session, catalogue and terminal parser."""
import re
import subprocess
import test_agent_tui as agent


class ProjectTerminal(agent.Terminal):
    width = 160
    height = 40

    def launch_agent(self):
        self.instruction = self.project / "AGENTS.md"
        declaration = getattr(self, "declaration", '{"path":"no-such-dir"}')
        self.instruction.write_text(
            'Do not execute examples.\n<!-- kiana-check ' + declaration + ' -->\n'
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


class ProjectChecks(ProjectTerminal):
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


    def test_history_reads_a_local_commit_without_changing_the_checkout(self):
        self.key("\x1b[B\r", "Kiana Agent")
        def git(*args):
            return subprocess.check_output(
                ["git", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
                 "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null", *args],
                cwd=self.project, text=True,
            ).strip()
        git("init", "-q")
        path = self.project / "legacy report.py"
        path.write_text("legacy = 123\n")
        git("add", "--", path.name)
        git("commit", "-qm", "Compatibility check")
        path.write_text("legacy = 456\n")
        before = git("status", "--porcelain")
        view = self.send('/context history "legacy report.py" legacy', "Compatibility check")
        self.assertIn(git("rev-parse", "HEAD"), view)
        self.assertIn("+legacy = 123", view)
        self.assertEqual(before, git("status", "--porcelain"))
        self.assertFalse(self.requests)
        self.quit()

    def test_untrusted_project_cannot_use_diagnostics(self):
        self.key("\x1b[B" * 2 + "\r", "Kiana Agent")
        # Identical notices need not repaint twice. Dismiss each one with
        # a local, visibly different action before exercising the next route.
        for command in ("/context check", "/context history AGENTS.md check", "/skills check check-fixture", "/skills copies"):
            self.send(command, "空闲的本地受信项目")
            self.send("/status", "会话编号")
        self.assertFalse(self.requests)
        self.quit()


class MovedProjectChecks(ProjectTerminal):
    declaration = '{"testTarget":"tests/unit"}'

    def test_moved_test_target_measures_discovery_and_not_exit_code_alone(self):
        # Use a fixed command owned by this harness. The instruction text is
        # data for /context check and is never passed to a command interpreter.
        import sys
        old = self.project / "tests" / "unit"
        current = self.project / "packages" / "core" / "tests"
        old.mkdir(parents=True)
        current.parent.mkdir(parents=True)
        (old / "test_sample.py").write_text(
            "import unittest\nclass Sample(unittest.TestCase):\n"
            "    def test_left(self): self.assertEqual(2 + 2, 4)\n"
            "    def test_right(self): self.assertTrue('sample')\n"
        )
        old.rename(current)
        self.key("\x1b[B\r", "Kiana Agent")
        view = self.send("/context check", "已过期")
        self.assertIn("AGENTS.md:2", view)
        self.assertIn("tests/unit", view)
        def discover(entry):
            # The empty legacy parent still exists, so a stale discovery glob
            # can finish without a failure and without exercising the moved suite.
            result = subprocess.run(
                [sys.executable, "-B", "-m", "unittest", "discover", "-s",
                 str(entry.parent), "-p", "test_*.py"],
                cwd=self.project, capture_output=True, text=True, check=False,
            )
            # Python 3.12 and later exit 5 when discovery finds no tests.
            self.assertIn(result.returncode, (0, 5), result.stderr)
            return int(re.search(r"Ran (\d+) tests?", result.stderr).group(1))
        (current / "__init__.py").touch()
        self.assertEqual(discover(old), 0)
        self.assertEqual(discover(current), 2)
        self.assertFalse(self.requests)
        self.quit()

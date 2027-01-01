"""Break each kind of rule on purpose and check that the self-check notices."""

from pathlib import Path
import json
import shutil
import subprocess
import tempfile
import tomllib
import unittest

import check_dev_rules
import devloop
import rules_for

ROOT = devloop.ROOT
LESSONS = devloop.LESSONS


class DevRules(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        """Copy only the governed files. Other tracked names become empty files."""
        cls.folder = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.folder.cleanup)
        cls.root = Path(cls.folder.name)
        subprocess.run(["git", "init", "-q", cls.root], check=True)
        real = ("AGENTS.md", "CLAUDE.md", devloop.RULES, devloop.DECISIONS, check_dev_rules.GATE,
                "docs/wiki/10-engineering-operations.md", "docs/wiki/13-release-and-compatibility.md")
        guarded_files = {g.split("::")[0].split(" ")[0] for r in devloop.read_rules(ROOT) for g in r.guards if "::" in g}
        for name in check_dev_rules.files_in(ROOT):
            if name.startswith("third_party/"):
                continue
            target = cls.root / name
            target.parent.mkdir(parents=True, exist_ok=True)
            if name in real or name in guarded_files or name.startswith(("scripts/precheck", ".githooks/", LESSONS)):
                shutil.copyfile(ROOT / name, target)
            else:
                target.touch()
        keep = cls.root / "third_party/codex/REVISION"
        keep.parent.mkdir(parents=True)
        keep.touch()
        # All mutations below replace file contents only. Keep the fixture's names, never its check results.
        cls.names = frozenset(check_dev_rules.files_in(cls.root))

    def errors(self, name=None, old=None, new=None):
        """Errors after one replacement, leaving the shared copy as it was."""
        names = self.names
        path = self.root / name if name else None
        before = path.read_text(encoding="utf-8") if path else ""
        if path:
            self.assertIn(old, before)
            path.write_text(before.replace(old, new, 1), encoding="utf-8")
        try:
            rules = devloop.read_rules(self.root)
            return "\n".join([
                *check_dev_rules.guide_errors(self.root), *check_dev_rules.lesson_errors(self.root, names, rules, True),
                *check_dev_rules.rule_errors(self.root, names, rules), *check_dev_rules.decision_errors(self.root, names),
                *check_dev_rules.check_table_errors(self.root, names)])
        finally:
            if path:
                path.write_text(before, encoding="utf-8")

    def test_the_repository_itself_is_clean(self):
        self.assertEqual(self.errors(), "")
        self.assertEqual(check_dev_rules.check(ROOT)[0], [])

    def test_guide_stays_short_and_single(self):
        self.assertIn("AGENTS.md：", self.errors("AGENTS.md", "## 开工", "## 开工\n" + "多一行\n" * 60))
        self.assertIn("只能写一行", self.errors("CLAUDE.md", "@AGENTS.md", "@AGENTS.md\n另一条规则"))

    def test_guide_links_must_exist(self):
        self.assertIn("不存在", self.errors("AGENTS.md", "(docs/wiki/00-README.md)", "(docs/wiki/gone.md)"))
        self.assertIn("标题不存在", self.errors("AGENTS.md", "(docs/wiki/10-engineering-operations.md#几个-agent-一起干)",
                                                   "(docs/wiki/10-engineering-operations.md#gone-heading)"))
        self.assertIn("不存在", self.errors("AGENTS.md", "`third_party/codex/REVISION`", "`docs/wiki/gone-dir/page.md`"))

    def test_lessons_need_evidence_real_dates_and_live_paths(self):
        page = f"{LESSONS}/delivery.md"
        self.assertIn("证据要有", self.errors(page, "- 证据：`28de1fbe`、`d0291e5a`、`88be8b38`、`5b3df0fa`、#303", "- 证据：大家都知道"))
        self.assertIn("例子要以出错的提交号开头", self.errors(page, "- 例子：`5b3df0fa` 放宽了", "- 例子：以前"))
        self.assertIn("缺证据", self.errors(page, "- 证据：`28de1fbe`、`d0291e5a`、`88be8b38`、`5b3df0fa`、#303\n", ""))
        self.assertIn("真实日期", self.errors(page, "- 见过：2026-12-22\n", "- 见过：2026-13-40\n"))
        self.assertIn("没有对应的文件", self.errors(page, "`crates/*/tests/**/*.rs`", "`crates/gone/**`"))
        self.assertIn("不在规则表里", self.errors(page, "已升级 R12", "已升级 R99"))
        self.assertIn("编号重复", self.errors(page, "## ci-02", "## ci-01"))
        settings = f"{LESSONS}/settings.md"
        self.assertIn("检查里写的 scripts/check_gone.py 不存在",
                      self.errors(settings, "- 检查：`scripts/check_settings_lists.py`", "- 检查：`scripts/check_gone.py`"))
        # Explanatory text in "检查" is still allowed, as long as any script path it names is real.
        self.assertNotIn("检查里写的", self.errors(settings, "- 检查：`scripts/check_settings_lists.py`", "- 检查：还没有，靠人看"))

    def test_missing_commit_is_reported(self):
        self.assertTrue(check_dev_rules.commit_exists("HEAD", ROOT))
        self.assertFalse(check_dev_rules.commit_exists("0123456789abcdef", ROOT))

    def test_rules_must_point_at_checks_that_exist_and_run(self):
        self.assertIn("不存在", self.errors(devloop.RULES, "scripts/check_i18n_catalog.py", "scripts/check_gone.py"))
        self.assertIn("写着在 CI 跑", self.errors(devloop.RULES, "`scripts/commit_record.py` | 推送前 |", "`scripts/commit_record.py` | 推送前、CI |"))
        # CI names script tests by pattern. A test elsewhere does not run just because its name fits.
        self.assertIn("写着在 CI 跑", self.errors(devloop.RULES, "`scripts/test_release.py` `scripts/test_release_auto.py`",
                                               "`evals/suites/engineering/heldout/ablation/test_execute.py`"))
        self.assertIn("没有写由什么守住", self.errors(devloop.RULES, "| 靠人看 | 评审 |", "| 大家注意 | 评审 |"))

    def test_renamed_guard_test_leaves_rule_unprotected(self):
        # 1) Renaming the test function in the guard test file breaks the rule that points at it.
        env_test = "crates/kiana-config/tests/env_registry.rs"
        errors = self.errors(env_test, "fn every_kiana_env_literal_is_registered(", "fn renamed_guard_test(")
        self.assertIn("R09：守门测试", errors)
        self.assertIn("没人守了", errors)
        # 2) Pointing a rule at a nonexistent test name in an existing file fails the same way.
        names = self.names
        rules = tuple(r if r.id != "R10" else r.__class__(
            r.id, r.text, r.paths, (cli_target := "crates/kiana-coding-agent/tests/config_settings_cli.rs::gone_test",), r.when, r.line)
            for r in devloop.read_rules(self.root))
        errors = "\n".join(check_dev_rules.rule_errors(self.root, names, rules))
        self.assertIn("R10", errors)
        self.assertIn(cli_target, errors)
        self.assertIn("不存在或已改名，这条规则没人守了", errors)

    def test_decisions_stay_short_and_sourced(self):
        self.assertIn("缺出处", self.errors(devloop.DECISIONS, "| #223 |", "| 聊天里说的 |"))
        self.assertIn("上限", self.errors(devloop.DECISIONS, "# 长期决定", "# 长期决定\n" + "\n" * 40))

    def test_check_table_points_at_real_targets_and_ci(self):
        table = devloop.CHECKS
        self.assertIn("没有测试", self.errors(table, '"--test", "suite_settings"', '"--test", "gone"'))
        self.assertIn("没有测试", self.errors(table, '"env_registry::"', '"gone::"'))
        self.assertIn("CI 没有兜底", self.errors(table, "scripts/check_i18n_catalog.py", "scripts/precheck.py"))
        self.assertIn("CI 没有兜底", self.errors(check_dev_rules.GATE, "run: python3 -B scripts/check_settings_lists.py", "run: true"))


class RulePaths(unittest.TestCase):
    def test_literal_and_wildcard_paths_match_the_original_full_scan(self):
        names = frozenset(("a/b.rs", "a/x/c.rs", "a/(d)[e]+?.rs", "a/bXrs", "目录/文件.md"))
        patterns = ["a/b.rs", "a/b.rs$", "a/(d)[e]+?.rs", "a/[b].rs", "a/(b).rs", "a/b?rs", "目录/文件.md",
                    "!a/missing", "a/*/c.rs", "a/*.rs", "a/c*.rs", "a/**/b.rs", "a/**/c.rs", "gone", "gone"]
        for files in (names, names - {"a/b.rs"}, frozenset()):
            expected = [p for p in patterns if not p.startswith("!")
                        and not any(devloop.glob_regex(p).fullmatch(n) for n in files)]
            self.assertEqual(check_dev_rules.unmatched(patterns, files), expected)
        self.assertIn("a/b.rs", check_dev_rules.unmatched(patterns, names - {"a/b.rs"}))


class Brief(unittest.TestCase):
    def test_only_related_items_and_always_small(self):
        web = rules_for.brief(["cloud/web/app.js"])
        self.assertIn("D06", web)
        self.assertNotIn("R09", web)
        settings = rules_for.brief(["crates/kiana-config/src/settings/env_registry.rs"])
        for wanted in ("R09", "R10", "设置和变量测试"):
            self.assertIn(wanted, settings)
        settings_test = rules_for.brief(["crates/kiana-config/tests/env_registry.rs"])
        self.assertIn("R10", settings_test)
        self.assertNotIn("agent_tui", settings_test)
        self.assertNotIn("R07", settings_test)
        everything = rules_for.brief(check_dev_rules.files_in(ROOT))
        self.assertLessEqual(len(everything.encode("utf-8")), rules_for.LIMIT)
        self.assertIn("条范围更宽的没列", everything)

    def test_long_groups_keep_specific_items_and_use_the_byte_budget(self):
        sections = [("A", [f"a{i} " + "字" * 40 for i in range(20)]), ("B", [f"b{i} " + "字" * 40 for i in range(20)])]
        text = rules_for.fit(sections, limit=800)
        self.assertLessEqual(len(text.encode("utf-8")), 800)
        self.assertIn("b2 ", text, "不应把每组删到只剩 1 条就提前停手")

    def test_rust_style_rules_survive_and_stay_in_rust_scope(self):
        rust_files = [
            "crates/kiana-tools/src/lib.rs",
            "crates/kiana-session/src/agent_session/mod.rs",
            "crates/kiana-config/src/settings/env_registry.rs",
            "crates/kiana-policy/src/lib.rs",
            "crates/kiana-policy/src/hooks/runner/execute.rs",
            "crates/kiana-sandbox/src/lib.rs",
            "crates/kiana-coding-agent/src/agent_tui/mod.rs",
            "crates/kiana-memory/src/store/manifest.rs",
            "crates/kiana-extensions/src/builtins/mcp/contract.rs",
            "crates/kiana-ai/src/lib.rs",
            "crates/kiana-protocol/src/lib.rs",
            "crates/kiana-server/src/lib.rs",
            "crates/kiana-core/src/lib.rs",
            "crates/kiana-env/src/lib.rs",
            "crates/kiana-session/tests/subagent_work_durable.rs",
        ]
        general_ids = [f"R{n}" for n in range(20, 27)]
        for path in rust_files:
            self.assertTrue((ROOT / path).is_file(), path)
            brief = rules_for.brief([path])
            self.assertLessEqual(len(brief.encode("utf-8")), rules_for.LIMIT, path)
            for rule_id in general_ids:
                self.assertIn(f"- {rule_id} ", brief, f"{path} 缺 {rule_id}")
            tui = "agent_tui" in path
            self.assertEqual("- R27 " in brief, tui, path)
        for non_rust in (["cloud/web/app.js"], ["crates/kiana-config/Cargo.toml"]):
            brief = rules_for.brief(non_rust)
            self.assertLessEqual(len(brief.encode("utf-8")), rules_for.LIMIT)
            self.assertNotIn("- R27 ", brief)
            self.assertFalse(any(f"- {rule_id} " in brief for rule_id in general_ids), non_rust)

    def test_globs(self):
        self.assertTrue(devloop.matches("a/b/c.rs", ["a/**/*.rs"]))
        self.assertTrue(devloop.matches("a/c.rs", ["a/**/*.rs"]))
        self.assertFalse(devloop.matches("a/b/c.rs", ["a/*.rs"]))
        self.assertFalse(devloop.matches("a/x/c.rs", ["a/**", "!a/x/**"]))


class PythonTools(unittest.TestCase):
    # The gate-contract job installs ruff and runs this. Other jobs and computers may not have it.
    @unittest.skipUnless(shutil.which("ruff"), "needs ruff from scripts/requirements-dev.txt")
    def test_python_lint_checks_existing_and_new_scripts(self):
        ruff = shutil.which("ruff")
        checks = json.loads((ROOT / "scripts/precheck.json").read_text(encoding="utf-8"))["checks"]
        command = next(check["run"] for check in checks if check["name"] == "Python 常见错误")
        self.assertIn("ruff check --config 'include = [\"scripts/**/*.py\"]' scripts",
                      (ROOT / ".github/workflows/gate-check.yml").read_text(encoding="utf-8"))
        listed = subprocess.run([ruff, *command[1:-1], "--show-files", command[-1]], cwd=ROOT,
                                capture_output=True, text=True, check=True)
        covered = {Path(line).resolve() for line in listed.stdout.splitlines()}
        tracked = subprocess.run(["git", "ls-files", "scripts/*.py"], cwd=ROOT,
                                 capture_output=True, text=True, check=True)
        expected = {(ROOT / line).resolve() for line in tracked.stdout.splitlines()}
        self.assertTrue(expected)
        self.assertFalse(expected - covered, f"ruff missed: {expected - covered}")
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            shutil.copyfile(ROOT / "pyproject.toml", root / "pyproject.toml")
            (root / "scripts/nested").mkdir(parents=True)
            for name in ("existing.py", "nested/new.py"):
                script = root / "scripts" / name
                script.write_text("print(undefined_name)\n", encoding="utf-8")
                run = subprocess.run([ruff, *command[1:]], cwd=root, capture_output=True, text=True)
                self.assertNotEqual(run.returncode, 0, run.stdout + run.stderr)
                self.assertIn("F821", run.stdout)
                self.assertIn(name, run.stdout)
                script.unlink()

    def test_pyright_paths_match_real_files(self):
        config = tomllib.loads((ROOT / "pyproject.toml").read_text(encoding="utf-8"))["tool"]["pyright"]
        for pattern in config["include"]:
            self.assertTrue(any(path.is_file() for path in ROOT.glob(pattern)), f"pyright 的 {pattern} 没有匹配到文件")


if __name__ == "__main__":
    unittest.main()

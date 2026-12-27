#!/usr/bin/env python3
"""核对 Dependabot 配置、依赖更新文档和 PR 检查的约定。

只读仓库文本，不联网，不依赖 PyYAML。
"""

from datetime import date
from fnmatch import fnmatchcase
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[1]
CONFIG = ROOT / ".github" / "dependabot.yml"
DOC = ROOT / "docs" / "wiki" / "01-development.md"
WORKFLOWS = ROOT / ".github" / "workflows"

CARGO_DIRECTORIES = {"/", "/cloud", "/ide/native"}
NPM_DIRECTORIES = {"/cloud", "/desktop", "/ide", "/ide/extension", "/sdks/typescript"}


def strip_comment(line):
    out = []
    quote = None
    for char in line:
        if quote:
            out.append(char)
            if char == quote:
                quote = None
        elif char in "\"'":
            quote = char
            out.append(char)
        elif char == "#" and (not out or out[-1].isspace()):
            break
        else:
            out.append(char)
    return "".join(out).rstrip()


def tokenize(text):
    tokens = []
    for number, raw in enumerate(text.splitlines(), 1):
        leading = raw[: len(raw) - len(raw.lstrip())]
        if "\t" in leading:
            raise ValueError(f"第 {number} 行用了 tab 缩进")
        line = strip_comment(raw)
        if not line.strip():
            continue
        indent = len(line) - len(line.lstrip(" "))
        content = line.strip()
        if content.startswith("- "):
            tokens.append((number, indent, "-"))
            tokens.append((number, indent + 2, content[2:].strip()))
        else:
            tokens.append((number, indent, content))
    return tokens


def scalar(text):
    text = text.strip()
    if len(text) >= 2 and text[0] == text[-1] and text[0] in "\"'":
        return text[1:-1]
    if text in ("true", "false"):
        return text == "true"
    if re.fullmatch(r"-?\d+", text):
        return int(text)
    return text


KEY = re.compile(r"^[A-Za-z0-9_.\-]+$")


def is_mapping(text):
    if not text or text[0] in "\"'":
        return False
    key, sep, _ = text.partition(":")
    return bool(sep) and bool(KEY.fullmatch(key.strip()))


class MiniYaml:
    """只够读 dependabot.yml 这种缩进块的解析器：映射、列表、标量。"""

    def __init__(self, text):
        self.tokens = tokenize(text)

    def parse(self):
        if not self.tokens:
            return None
        value, pos = self.node(0)
        if pos != len(self.tokens):
            number, _, content = self.tokens[pos]
            raise ValueError(f"第 {number} 行无法解析：{content}")
        return value

    def node(self, pos):
        _, indent, content = self.tokens[pos]
        if content == "-":
            return self.sequence(pos, indent)
        if is_mapping(content):
            return self.mapping(pos, indent)
        return scalar(content), pos + 1

    def sequence(self, pos, indent):
        items = []
        while pos < len(self.tokens) and self.tokens[pos][1] == indent and self.tokens[pos][2] == "-":
            pos += 1
            if pos >= len(self.tokens) or self.tokens[pos][1] <= indent:
                items.append(None)
                continue
            value, pos = self.node(pos)
            items.append(value)
        return items, pos

    def mapping(self, pos, indent):
        result = {}
        while pos < len(self.tokens) and self.tokens[pos][1] == indent:
            number, _, content = self.tokens[pos]
            if content == "-":
                break
            key, sep, rest = content.partition(":")
            if not sep or not KEY.fullmatch(key.strip()):
                raise ValueError(f"第 {number} 行不是键值：{content}")
            key = key.strip()
            if key in result:
                raise ValueError(f"第 {number} 行重复的键：{key}")
            rest = rest.strip()
            pos += 1
            if rest:
                result[key] = scalar(rest)
            elif pos < len(self.tokens) and self.tokens[pos][1] > indent:
                result[key], pos = self.node(pos)
            else:
                result[key] = None
        return result, pos


class DependabotConfig(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw = CONFIG.read_text(encoding="utf-8")
        cls.data = MiniYaml(cls.raw).parse()
        cls.entries = cls.data["updates"]
        cls.by_ecosystem = {entry["package-ecosystem"]: entry for entry in cls.entries}

    def test_config_exists_without_renovate(self):
        self.assertTrue(CONFIG.is_file())
        self.assertFalse((ROOT / "renovate.json").exists())
        self.assertNotIn("\t", self.raw)

    def test_version_and_ecosystems(self):
        self.assertEqual(self.data["version"], 2)
        self.assertEqual(len(self.entries), 3)
        self.assertEqual({entry["package-ecosystem"] for entry in self.entries},
                         {"cargo", "npm", "github-actions"})

    def test_directories(self):
        cargo = self.by_ecosystem["cargo"]
        npm = self.by_ecosystem["npm"]
        actions = self.by_ecosystem["github-actions"]
        self.assertEqual(set(cargo["directories"]), CARGO_DIRECTORIES)
        self.assertEqual(set(npm["directories"]), NPM_DIRECTORIES)
        self.assertEqual(actions["directory"], "/")
        self.assertNotIn("/third_party/codex", cargo["directories"])
        self.assertNotIn("/third_party/codex", npm["directories"])

    def test_schedule_is_weekly(self):
        for ecosystem, entry in self.by_ecosystem.items():
            with self.subTest(ecosystem=ecosystem):
                self.assertEqual(entry["schedule"]["interval"], "weekly")

    def test_cooldown_waits_seven_days(self):
        for ecosystem, entry in self.by_ecosystem.items():
            with self.subTest(ecosystem=ecosystem):
                self.assertEqual(entry["cooldown"]["default-days"], 7)

    def test_target_branch_is_dev(self):
        for ecosystem, entry in self.by_ecosystem.items():
            with self.subTest(ecosystem=ecosystem):
                self.assertEqual(entry["target-branch"], "dev")

    def test_groups_merge_each_category(self):
        for ecosystem, entry in self.by_ecosystem.items():
            with self.subTest(ecosystem=ecosystem):
                groups = entry["groups"]
                self.assertTrue(groups, "缺少 groups 分组")
                self.assertTrue(any("*" in group["patterns"] for group in groups.values()),
                                "groups 的 patterns 要包含 *")

    def test_open_pull_requests_limit_total_is_at_most_six(self):
        limits = []
        for ecosystem, entry in self.by_ecosystem.items():
            with self.subTest(ecosystem=ecosystem):
                limit = entry["open-pull-requests-limit"]
                self.assertIsInstance(limit, int)
                self.assertGreater(limit, 0)
                limits.append(limit)
        self.assertLessEqual(sum(limits), 6, f"普通升级 PR 上限合计 {sum(limits)} 超过 6")

    def test_third_party_codex_is_excluded(self):
        patterns = self.by_ecosystem["cargo"]["exclude-paths"]
        self.assertTrue(any(fnmatchcase("third_party/codex/codex-rs/tui/Cargo.toml", pattern)
                            for pattern in patterns),
                        "cargo 的 exclude-paths 要排除 third_party/codex/**")

    def test_no_auto_merge(self):
        lowered = self.raw.lower()
        for word in ("auto-merge", "automerge", "auto_merge", "multi-ecosystem-groups"):
            with self.subTest(word=word):
                self.assertNotIn(word, lowered)


class PullRequestChecks(unittest.TestCase):
    def test_pr_workflows_need_no_secrets_and_accept_dev(self):
        for name in ("gate-check.yml", "cloud.yml", "ide.yml"):
            text = (WORKFLOWS / name).read_text(encoding="utf-8")
            with self.subTest(workflow=name):
                self.assertIn("branches-ignore: [next]", text)
                self.assertNotIn("secrets.", text)

    def test_cloud_preview_skips_dependabot_and_keeps_secret_in_deploy(self):
        text = (WORKFLOWS / "cloud-preview.yml").read_text(encoding="utf-8")
        self.assertIn("CLOUDFLARE_API_TOKEN: ${{ secrets.KIANA_PREVIEW_TOKEN }}", text)
        guard, sep, deploy = text.partition("\n  deploy:\n")
        self.assertTrue(sep, "找不到 deploy 任务")
        self.assertIn("dependabot[bot]", guard)
        self.assertIn("dependabot[bot]", deploy)
        self.assertNotIn("secrets.", guard)
        self.assertIn("secrets.", deploy)


class DependencyDocs(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.text = DOC.read_text(encoding="utf-8")

    def test_documents_dependabot_scope_and_policy(self):
        for phrase in (".github/dependabot.yml", "third_party/codex", "R06", "R17", "R28",
                       "每周至少", "工程效率与发布负责人", "不自动合并", "最多 6 个", "7 天",
                       "dev", "master"):
            with self.subTest(phrase=phrase):
                self.assertIn(phrase, self.text)

    def test_documents_security_update_flow(self):
        for phrase in ("安全更新", "Dependency graph", "Dependabot alerts",
                       "Dependabot security updates", "Code security and analysis",
                       "不要直接合进", "cherry-pick"):
            with self.subTest(phrase=phrase):
                self.assertIn(phrase, self.text)

    def test_documents_who_and_how_often(self):
        for phrase in ("谁看、多久看一次", "每周至少查看一次", "尽快查看"):
            with self.subTest(phrase=phrase):
                self.assertIn(phrase, self.text)

    def test_documents_pr_checks(self):
        for phrase in ("dependabot[bot]", "KIANA_PREVIEW_TOKEN", "跳过而不是失败", "gate-contract"):
            with self.subTest(phrase=phrase):
                self.assertIn(phrase, self.text)

    def test_documents_known_limits_and_reviewed_date(self):
        for phrase in ("已知限制", "dtolnay/rust-toolchain", "cloud-preview.yml"):
            with self.subTest(phrase=phrase):
                self.assertIn(phrase, self.text)
        match = re.search(r"最后核对\s*\|\s*(\d{4}-\d{2}-\d{2})", self.text)
        self.assertIsNotNone(match)
        self.assertGreaterEqual(date.fromisoformat(match[1]), date(2026, 12, 27))

    def test_documents_have_no_plan_markers(self):
        for marker in ("**在做**", "**计划中**", "计划中", "未实现", "尚未"):
            with self.subTest(marker=marker):
                self.assertNotIn(marker, self.text)


if __name__ == "__main__":
    unittest.main()

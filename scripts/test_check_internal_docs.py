#!/usr/bin/env python3
"""检查 #397：内置文档与当前源码一致嵌入、提示词引用真实文档、<docs> 段短且不塞目录。"""

import os
import re
import unittest
from pathlib import Path


def repo_root() -> Path:
    override = os.environ.get("KIANA_INTERNAL_DOCS_ROOT")
    if override:
        return Path(override)
    return Path(__file__).resolve().parents[1]


class InternalDocsChecks(unittest.TestCase):
    def setUp(self) -> None:
        self.root = repo_root()
        self.user_docs = self.root / "docs" / "wiki" / "user"

    def read(self, rel: str) -> str:
        return (self.root / rel).read_text(encoding="utf-8")

    def default_docs(self) -> str:
        text = self.read("crates/kiana-resources/src/system_prompt.rs")
        match = re.search(r'const DEFAULT_DOCS: &str =\s*"([^"]*)"', text)
        self.assertIsNotNone(match, "DEFAULT_DOCS must be a plain string literal")
        return match.group(1)

    def test_docs_prompt_section_is_short_and_has_no_catalog(self) -> None:
        body = self.default_docs()
        wrapped = f"<docs>\n{body}\n</docs>"
        self.assertLess(len(wrapped), 300, f"<docs> block too long: {len(wrapped)}")
        self.assertIn("internal_docs", body)
        for rel in [
            "crates/kiana-resources/src/system_prompt.rs",
            "crates/kiana-resources/src/system_prompt/layered.rs",
        ]:
            text = self.read(rel)
            self.assertNotIn("DOCS_PATHS", text)
            self.assertNotIn('"docs_paths".into()', text)

    def test_referenced_markdown_docs_exist(self) -> None:
        sources = [
            self.default_docs(),
            self.read("crates/kiana-coding-agent/src/internal_docs.rs"),
            self.read("crates/kiana-resources/src/internal_docs.rs"),
        ]
        refs = set()
        for text in sources:
            refs.update(re.findall(r"[\w-]+\.md\b", text))
        self.assertTrue(refs, "expected at least one .md reference in docs prompt/tool")
        for name in sorted(refs):
            with self.subTest(doc=name):
                self.assertTrue((self.user_docs / name).is_file(), f"missing docs/wiki/user/{name}")
                self.assertGreater((self.user_docs / name).stat().st_size, 0)

    def test_embedded_docs_cover_all_user_docs_and_acceptance_pages(self) -> None:
        text = self.read("crates/kiana-resources/src/internal_docs.rs")
        embedded = re.findall(r'include_str!\("\.\./\.\./\.\./docs/wiki/user/([^"]+)"\)', text)
        on_disk = sorted(p.name for p in self.user_docs.glob("*.md"))
        self.assertEqual(sorted(embedded), on_disk, "embedded docs must match docs/wiki/user/*.md exactly")
        self.assertEqual(len(embedded), len(set(embedded)), "duplicate include_str! entries")
        for name in embedded:
            with self.subTest(embedded=name):
                self.assertTrue((self.user_docs / name).is_file(), f"missing {name}")
        needles = {
            "mcp.md": "kiana mcp add",
            "keybindings.md": "keybindings.json",
            "permissions.md": "read-only",
        }
        for name, needle in needles.items():
            content = (self.user_docs / name).read_text(encoding="utf-8")
            self.assertIn(needle, content, f"{name} lost actionable content {needle!r}")

    def test_tool_is_registered_and_classified_read_only(self) -> None:
        self.assertIn("pub mod internal_docs;", self.read("crates/kiana-coding-agent/src/lib.rs"))
        self.assertIn("pub mod internal_docs;", self.read("crates/kiana-resources/src/lib.rs"))
        services = self.read("crates/kiana-coding-agent/src/app/runtime_services.rs")
        self.assertIn("crate::internal_docs::internal_docs_extension", services)
        policy = self.read("crates/kiana-policy/src/request.rs")
        self.assertIn('if tool_name == "internal_docs"', policy)


if __name__ == "__main__":
    unittest.main()

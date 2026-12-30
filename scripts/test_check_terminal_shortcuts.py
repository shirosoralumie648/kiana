"""scripts/check_terminal_shortcuts.py 的坏代码回归测试。"""

from contextlib import redirect_stderr, redirect_stdout
import io
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import check_terminal_shortcuts as guard


class TerminalShortcutsTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.source_path = self.root / guard.SOURCE
        self.wiki_path = self.root / guard.WIKI
        self.source_path.parent.mkdir(parents=True, exist_ok=True)
        self.wiki_path.parent.mkdir(parents=True, exist_ok=True)
        actions = list(guard.ROWS)
        entries = "\n".join(f'    ("key{i}", {action}),' for i, action in enumerate(actions))
        self.source_path.write_text(
            f"const CHAT: &[(&str, Action)] = &[\n{entries}\n];\n", encoding="utf-8")
        rows = "\n".join(
            f"| {guard.ROWS[action]} | `key{i}` | 同左 |" for i, action in enumerate(actions))
        self.wiki_path.write_text(
            f"| 操作 | Agent | Work |\n| --- | --- | --- |\n{rows}\n", encoding="utf-8")

    def run_main(self):
        output = io.StringIO()
        with patch.object(guard, "ROOT", self.root), \
                redirect_stdout(output), redirect_stderr(output):
            status = guard.main()
        return status, output.getvalue()

    def test_matching_bindings_pass(self):
        status, output = self.run_main()
        self.assertEqual(status, 0, output)
        self.assertIn(f"{len(guard.ROWS)} 项共享快捷键与 Rust 绑定一致", output)

    def test_wrong_wiki_key_fails(self):
        wiki = self.wiki_path.read_text(encoding="utf-8")
        self.wiki_path.write_text(wiki.replace("`key0`", "`keyX`", 1), encoding="utf-8")
        status, output = self.run_main()
        self.assertEqual(status, 1)
        self.assertIn(guard.ROWS["Send"], output)
        self.assertIn("keyx", output)

    def test_missing_wiki_row_fails(self):
        label = guard.ROWS["Cancel"]
        wiki = self.wiki_path.read_text(encoding="utf-8")
        lines = [line for line in wiki.splitlines() if not line.startswith(f"| {label} |")]
        self.wiki_path.write_text("\n".join(lines) + "\n", encoding="utf-8")
        status, output = self.run_main()
        self.assertEqual(status, 1)
        self.assertIn(f"缺少快捷键行 {label}", output)

    def test_mismatched_source_action_fails(self):
        source = self.source_path.read_text(encoding="utf-8")
        self.source_path.write_text(source.replace('("key0", Send)', '("key0", Cancel)'),
                                    encoding="utf-8")
        status, output = self.run_main()
        self.assertEqual(status, 1)
        self.assertIn("Send", output)

    def test_missing_table_and_duplicate_rows_raise(self):
        with self.assertRaisesRegex(ValueError, "找不到 CHAT 绑定表"):
            guard.bindings("fn main() {}")
        with self.assertRaisesRegex(ValueError, "重复的快捷键行"):
            guard.wiki_rows("| 发送 | `a` | `a` |\n| 发送 | `b` | `b` |\n")

    def test_wiki_keys_map_arrows_and_esc(self):
        self.assertEqual(guard.wiki_keys("`↑`、`Esc`、`Ctrl+↑`"),
                         {"up", "escape", "ctrl+up"})


if __name__ == "__main__":
    unittest.main()

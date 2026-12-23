"""Regressions for CLI documentation drift on either side of the comparison."""

import unittest

import check_cli_reference as guard


class CheckCliReferenceTests(unittest.TestCase):
    def check_change(self, path, change):
        def read(name):
            text = (guard.ROOT / name).read_text(encoding="utf-8")
            return change(text) if name == path else text

        return guard.verify(read)

    def test_missing_main_flag(self):
        def without_flag(text):
            return "\n".join(
                line for line in text.splitlines() if not line.startswith("| `--api-key-stdin`")
            )

        with self.assertRaisesRegex(ValueError, r"Wiki 表格缺少主选项：--api-key-stdin"):
            self.check_change(guard.REFERENCE, without_flag)

    def test_unpublished_dispatch_command(self):
        def with_new_command(text):
            return text.replace('Some("worktree") => {', 'Some("new-fixture-command") => {')

        with self.assertRaisesRegex(ValueError, r"Wiki 缺少子命令小节：new-fixture-command"):
            self.check_change(guard.CRATE / "app/subcommands.rs", with_new_command)

    def test_undocumented_parser_flag(self):
        def with_new_flag(text):
            return text.replace('arg == "--acp"', 'matches!(arg, "--acp" | "--fixture-acp")')

        with self.assertRaisesRegex(ValueError, r"Wiki 表格缺少主选项：--fixture-acp"):
            self.check_change(guard.CRATE / "cli/args.rs", with_new_flag)

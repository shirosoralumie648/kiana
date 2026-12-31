"""Snapshot guard for the assembled default system prompts."""

from __future__ import annotations

import io
import json
import shutil
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

import system_prompt_snapshot as snapshot_mod
from system_prompt_fake import STRICT_RULE
from system_prompt_snapshot import (
    DEFAULT_SNAPSHOT,
    REPO_ROOT,
    build_snapshot,
    canonical,
    diff_snapshot,
    main,
)


def run_cli(argv):
    out, err = io.StringIO(), io.StringIO()
    with redirect_stdout(out), redirect_stderr(err):
        code = main(argv)
    return code, out.getvalue(), err.getvalue()


def copy_sources(root):
    for rel in snapshot_mod.SOURCE_FILES:
        if "/system_prompt/" in rel:
            continue
        source = REPO_ROOT / rel
        target = root / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(source, target)
    shutil.copytree(
        REPO_ROOT / "crates/kiana-resources/src/system_prompt",
        root / "crates/kiana-resources/src/system_prompt",
    )


class SnapshotTest(unittest.TestCase):
    def test_repository_snapshot_is_current_and_complete(self):
        code, out, err = run_cli(["--check"])
        self.assertEqual(code, 0, err)
        self.assertIn("snapshot OK", out)
        snapshot = json.loads((REPO_ROOT / DEFAULT_SNAPSHOT).read_text(encoding="utf-8"))
        self.assertEqual(snapshot["schema"], 1)
        self.assertEqual(len(snapshot["variants"]), 11)
        self.assertGreaterEqual(len(snapshot["source_files"]), 18)
        self.assertIn("agent_precision", snapshot["variants"])
        self.assertIn(STRICT_RULE, snapshot["variants"]["agent_precision"])
        self.assertEqual(snapshot, build_snapshot(REPO_ROOT))
        self.assertEqual(canonical(snapshot), canonical(build_snapshot(REPO_ROOT)))

    def test_prompt_source_change_without_snapshot_update_fails_check(self):
        with tempfile.TemporaryDirectory(prefix="sp-snap-") as temp:
            root = Path(temp)
            copy_sources(root)
            snap_path = root / DEFAULT_SNAPSHOT
            snap_path.parent.mkdir(parents=True)
            shutil.copy2(REPO_ROOT / DEFAULT_SNAPSHOT, snap_path)

            code, out, err = run_cli(["--root", str(root), "--check"])
            self.assertEqual(code, 0, err)

            templates = root / "crates/kiana-resources/src/system_prompt/templates.rs"
            original = templates.read_text(encoding="utf-8")
            self.assertIn(STRICT_RULE, original)
            changed = original.replace(STRICT_RULE, "Be pleasant when answering.")
            self.assertNotEqual(changed, original)
            templates.write_text(changed, encoding="utf-8")

            code, out, err = run_cli(["--root", str(root), "--check"])
            self.assertEqual(code, 1)
            self.assertIn("stale", err)
            self.assertIn("templates.rs", err)
            self.assertIn("prompt variant changed", err)

            current = build_snapshot(root)
            self.assertNotIn(STRICT_RULE, current["variants"]["agent_precision"])
            self.assertTrue(diff_snapshot(json.loads(snap_path.read_text(encoding="utf-8")), current))

            code, out, err = run_cli(["--root", str(root), "--write"])
            self.assertEqual(code, 0, err)
            code, out, err = run_cli(["--root", str(root), "--check"])
            self.assertEqual(code, 0, err)
            updated = json.loads(snap_path.read_text(encoding="utf-8"))
            self.assertNotIn(STRICT_RULE, updated["variants"]["agent_precision"])

    def test_only_desk_prompts_include_the_ordered_skill_directory(self):
        variants = build_snapshot(REPO_ROOT)["variants"]
        intro = "勿复述目录，问答和小修改直接处理。\n"
        for name, text in variants.items():
            with self.subTest(name=name):
                if name in {"personal_desk", "personal_desk_ordered"}:
                    self.assertEqual(text.count(intro), 1)
                    listing = text.split(intro)[1].split("\n</mode_contract>")[0].splitlines()
                    self.assertEqual(len(listing), 9)
                    self.assertEqual(listing[0], "团队章程 组队定分工")
                    self.assertEqual(listing[-1], "收尾复盘 交付后总结")
                    self.assertNotIn("[pmp-team-charter]", text)
                else:
                    self.assertNotIn(intro, text)
                    self.assertNotIn("团队章程 组队定分工", text)

    def test_desk_hints_follow_the_source_without_changing_project_prompts(self):
        with tempfile.TemporaryDirectory(prefix="sp-desk-") as temp:
            root = Path(temp)
            copy_sources(root)
            baseline = build_snapshot(root)["variants"]
            pmp = root / "crates/kiana-resources/src/system_prompt/pmp.rs"
            original = pmp.read_text(encoding="utf-8")
            pmp.write_text(original.replace("组队定分工", "新用途"), encoding="utf-8")
            current = build_snapshot(root)["variants"]
            changed = {name for name in current if current[name] != baseline[name]}
            self.assertEqual(changed, {"personal_desk", "personal_desk_ordered"})
            for name in changed:
                self.assertEqual(current[name], baseline[name].replace("组队定分工", "新用途"))

            pmp.write_text(original.replace('TeamCharter => "组队定分工",', ''), encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "missing desk skill label for TeamCharter"):
                build_snapshot(root)

    def test_added_source_file_is_detected(self):
        with tempfile.TemporaryDirectory(prefix="sp-snap-") as temp:
            root = Path(temp)
            copy_sources(root)
            snap_path = root / DEFAULT_SNAPSHOT
            snap_path.parent.mkdir(parents=True)
            shutil.copy2(REPO_ROOT / DEFAULT_SNAPSHOT, snap_path)
            extra = root / "crates/kiana-resources/src/system_prompt/new_rule.txt"
            extra.write_text("new rule\n", encoding="utf-8")
            code, out, err = run_cli(["--root", str(root), "--check"])
            self.assertEqual(code, 1)
            self.assertIn("source file added", err)

    def test_missing_snapshot_fails_check(self):
        with tempfile.TemporaryDirectory(prefix="sp-snap-") as temp:
            root = Path(temp)
            copy_sources(root)
            code, out, err = run_cli(["--root", str(root), "--check"])
            self.assertEqual(code, 1)
            self.assertIn("snapshot missing", err)

    def test_print_variant_matches_assembled_text(self):
        code, out, err = run_cli(["--print-variant", "agent_precision"])
        self.assertEqual(code, 0, err)
        self.assertEqual(out, build_snapshot(REPO_ROOT)["variants"]["agent_precision"])


if __name__ == "__main__":
    unittest.main()

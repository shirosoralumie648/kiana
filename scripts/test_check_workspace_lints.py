"""Check lint inheritance against manifests without invoking the Rust toolchain."""

import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import check_workspace_lints as lint_check


class WorkspaceLintTests(unittest.TestCase):
    policy = "[workspace.lints.clippy]\n" + "".join(f'{name} = "deny"\n' for name in lint_check.LINTS)
    inherit = "[lints]\nworkspace = true\n"

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.members = {}
        for directory in (".", "cloud", "ide/native"):
            manifest = self.root / directory / "Cargo.toml"
            manifest.parent.mkdir(parents=True, exist_ok=True)
            if directory == ".":
                manifest.write_text('[workspace]\nmembers = ["crates/main"]\n' + self.policy)
                self.members[manifest] = []
                for path in ("crates/main", "internal/auto"):
                    member = self.root / path / "Cargo.toml"
                    member.parent.mkdir(parents=True)
                    member.write_text(f'[package]\nname = "{member.parent.name}"\n' + self.inherit)
                    self.members[manifest].append(member)
            else:
                manifest.write_text('[package]\nname = "standalone"\n[workspace]\n' + self.policy + self.inherit)
                self.members[manifest] = [manifest]

    def metadata(self, args, **kwargs):
        manifest = Path(args[args.index("--manifest-path") + 1])
        paths = self.members[manifest]
        return subprocess.CompletedProcess(
            args,
            0,
            json.dumps(
                {
                    "workspace_members": [str(p) for p in paths],
                    "packages": [{"id": str(p), "manifest_path": str(p)} for p in paths],
                }
            ),
        )

    def check(self):
        with patch.object(lint_check.subprocess, "run", side_effect=self.metadata):
            return lint_check.check(self.root)

    def test_inheritance_for_explicit_implicit_and_standalone_members(self):
        self.assertEqual(self.check(), [])
        for paths in self.members.values():
            for path in paths:
                with self.subTest(path=path):
                    saved = path.read_text()
                    path.write_text(saved.removesuffix(self.inherit))
                    self.assertEqual(self.check(), [f"{path}: expected [lints] workspace = true"])
                    path.write_text(saved)

    def test_member_cannot_override_inherited_policy(self):
        path = self.root / "crates/main/Cargo.toml"
        with path.open("a") as manifest:
            manifest.write('[lints.clippy]\ntodo = "warn"\n')
        self.assertEqual(self.check(), [f"{path}: expected [lints] workspace = true"])

    def test_each_workspace_rejects_weaker_policy(self):
        for manifest in self.members:
            with self.subTest(manifest=manifest):
                saved = manifest.read_text()
                manifest.write_text(saved.replace('todo = "deny"', 'todo = "warn"'))
                self.assertEqual(self.check(), [f"{manifest.relative_to(self.root)}: todo must be deny"])
                manifest.write_text(saved)

    def test_unlisted_first_party_crate(self):
        path = self.root / "crates/new/Cargo.toml"
        path.parent.mkdir()
        path.write_text('[package]\nname = "new"\n')
        self.assertEqual(self.check(), [f"{path}: first-party crate is not a workspace member"])

    def test_metadata_failure_is_an_error(self):
        failure = subprocess.CalledProcessError(1, ["cargo"], stderr="invalid workspace")
        with patch.object(lint_check.subprocess, "run", side_effect=failure):
            errors = lint_check.check(self.root)
        self.assertEqual(len(errors), 3)
        self.assertTrue(all("invalid workspace" in error for error in errors))


if __name__ == "__main__":
    unittest.main()

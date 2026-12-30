"""Check lint inheritance against manifests without invoking the Rust toolchain."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import check_workspace_lints as lint_check
import devloop
import precheck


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

    def test_inheritance_requires_a_boolean_in_the_actual_lints_table(self):
        path = self.root / "crates/main/Cargo.toml"
        package = path.read_text().removesuffix(self.inherit)
        for extra in (
            '[lints]\nworkspace = "true"\n',
            "[lints]\nworkspace = 1\n",
            "[lints]\nworkspace = false # workspace = true\n",
            'description = """\n[lints]\nworkspace = true\n"""\n',
            "[package.metadata.lints]\nworkspace = true\n",
        ):
            with self.subTest(extra=extra):
                path.write_text(package + extra)
                self.assertEqual(self.check(), [f"{path}: expected [lints] workspace = true"])

    def test_bom_cannot_hide_the_first_metadata_header(self):
        path = self.root / "crates/main/Cargo.toml"
        path.write_text(
            '\ufeff[package.metadata]\nlints.workspace = true\n[package]\nname = "main"\nversion = "0.1.0"\n',
            encoding="utf-8",
        )
        with patch.dict(sys.modules, {"tomllib": None}):
            self.assertTrue(any("UTF-8 BOM" in error for error in self.check()))

    def test_multiline_quotes_cannot_expose_fake_inheritance(self):
        path = self.root / "crates/main/Cargo.toml"
        package = path.read_text().removesuffix(self.inherit)
        for quote in ('"', "'"):
            for count in (4, 5):
                with self.subTest(quote=quote, count=count):
                    triple = quote * 3
                    path.write_text(
                        package + "[package.metadata]\n"
                        f"first = {triple}text{quote * count}\nsecond = {triple}\n"
                        f"[lints]\nworkspace = true\n{triple}\n"
                    )
                    self.assertTrue(any(str(path) in error for error in self.check()))
                    with patch.dict(sys.modules, {"tomllib": None}):
                        self.assertTrue(any("ambiguous multiline quotes" in error for error in self.check()))

    def test_quoted_keys_and_dotted_inheritance(self):
        path = self.root / "crates/main/Cargo.toml"
        path.write_text('"lints".workspace = true # inherit\n[package]\nname = "main"\n')
        self.assertEqual(self.check(), [])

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


class WorkspacePrecheckTests(unittest.TestCase):
    def planned(self, *paths):
        return precheck.plan(paths, devloop.read_checks())

    def test_manifest_changes_select_inheritance_but_docs_do_not(self):
        for path in ("Cargo.toml", "crates/new/Cargo.toml", "cloud/Cargo.toml", "ide/native/Cargo.toml"):
            fast = [item["run"] for item, _ in self.planned(path) if item["tier"] == precheck.FAST]
            self.assertIn(["python3", "-B", "scripts/check_dev_rules.py", "--only", "workspace-lints"], fast)
            self.assertFalse(any("clippy" in cmd for cmd in fast))
        self.assertFalse(
            any("workspace-lints" in item["run"] for item, _ in self.planned("docs/wiki/maintainer/rules.md"))
        )

    def test_clippy_scope_and_dispatch(self):
        for paths, flag in [
            (["Cargo.toml"], "--workspace"),
            (["Cargo.toml", "crates/kiana-ai/src/lib.rs"], "--workspace"),
            (["crates/kiana-ai/build.rs"], "kiana-ai"),
            (["crates/kiana-json/src/lib.rs"], "kiana-json"),
            (["cloud/src/lib.rs"], "wasm32-unknown-unknown"),
            (["ide/native/src/lib.rs"], "ide/native/Cargo.toml"),
        ]:
            with self.subTest(paths=paths):
                [(item, hit)] = [(i, h) for i, h in self.planned(*paths) if "clippy" in i["run"]]
                self.assertEqual(item["tier"], precheck.COMPILE)
                with (
                    patch.object(precheck.shutil, "which", return_value="cargo"),
                    patch.object(
                        precheck.subprocess, "run", return_value=subprocess.CompletedProcess([], 1, "lint error")
                    ) as run,
                ):
                    result = precheck.run_one(item, hit, devloop.ROOT)
                self.assertEqual(result["status"], precheck.FAIL)
                command = run.call_args.args[0]
                self.assertIn(flag, command)
                self.assertEqual(command[-3:], ["--", "-D", "warnings"])
                self.assertEqual(
                    run.call_args.kwargs["cwd"], devloop.ROOT / ("cloud" if paths[0].startswith("cloud/") else ".")
                )


if __name__ == "__main__":
    unittest.main()

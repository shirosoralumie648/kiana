"""Verify pinned source checks and the native client staging boundary."""

from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import build_codex_ui as ui


class CodexBuildTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.vendor = self.root / "vendor"
        self.source = self.root / "codex"
        self.target = self.root / "target"
        self.output = self.root / "release"
        for file in ("LICENSE", "NOTICE", "codex-rs/Cargo.lock", "codex-rs/Cargo.toml",
                     "codex-rs/cli/Cargo.toml", "codex-rs/rust-toolchain.toml",
                     "codex-rs/tui/Cargo.toml", "codex-rs/tui/src/lib.rs"):
            path = self.source / file
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(file)
        feedback = self.source / ui.FEEDBACK
        feedback.parent.mkdir(parents=True)
        feedback.write_text('const SENTRY_DSN: &str =\n    "https://key@ingest.sentry.io/45";')
        shutil.copytree(self.source, self.vendor)
        self.git("init", "-q")
        self.git("add", ".")
        self.git("-c", "user.email=test@example.com", "-c", "user.name=fixture", "-c", "commit.gpgsign=false",
                 "commit", "-q", "-m", "fixture")
        (self.vendor / "REVISION").write_text(self.git("rev-parse", "HEAD"))

    def git(self, *args):
        return subprocess.check_output(["git", *args], cwd=self.source, text=True)

    def test_native_crlf_checkout_preserves_the_pinned_bytes(self):
        # text=auto alone can change LF to CRLF even if core.autocrlf is false.
        shutil.copyfile(ui.ROOT / ".gitattributes", self.source / ".gitattributes")
        names = ("third_party/codex/codex-rs/tui/assets/style.css",
                 "third_party/codex/codex-rs/tui/src/example.snap",
                 "third_party/codex/NOTICE")
        original = b"first line\nsecond line\n"
        for name in names:
            file = self.source / name
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(original)
        self.git("-c", "core.autocrlf=false", "add", ".gitattributes", *names)
        dest = self.root / "windows"
        self.git("-c", "core.autocrlf=false", "-c", "core.eol=crlf",
                 "checkout-index", f"--prefix={dest.as_posix()}/", "--", *names)
        for name in names:
            self.assertEqual((dest / name).read_bytes(), original, name)

    def test_source_pins_revision_and_contents(self):
        ui.verify_source(self.source, self.vendor)
        with self.subTest("missing file"):
            file = self.vendor / ui.TUI / "src/lib.rs"
            file.unlink()
            with self.assertRaisesRegex(ValueError, "file list"):
                ui.verify_source(self.source, self.vendor)
        with self.subTest("modified file"):
            file.write_text("changed")
            with self.assertRaisesRegex(ValueError, "file differs"):
                ui.verify_source(self.source, self.vendor)
        with self.subTest("wrong revision"):
            (self.vendor / "REVISION").write_text("1" * 40)
            with self.assertRaisesRegex(ValueError, "Expected Codex"):
                ui.verify_source(self.source, self.vendor)

    def test_rejects_modified_workspace(self):
        (self.source / "codex-rs/Cargo.lock").write_text("changed")
        with self.assertRaisesRegex(ValueError, "clean Codex"):
            ui.verify_source(self.source, self.vendor)

    def test_client_must_support_both_transport_flags(self):
        with patch.object(ui.subprocess, "check_output", return_value="--remote-auth-token-env --no-alt-screen"):
            with self.assertRaisesRegex(ValueError, "lacks --remote$"):
                ui.verify_client("codex")

    def test_feedback_change_is_confined_to_the_build_copy(self):
        destination = self.root / "copy"
        destination.mkdir()
        (self.source / "local-only").write_text("ignored by the index")
        ui.stage_source(self.source, destination)
        self.assertIn("ingest.sentry.io", (self.source / ui.FEEDBACK).read_text())
        self.assertIn('const SENTRY_DSN: &str = "";', (destination / ui.FEEDBACK).read_text())
        self.assertNotIn("sentry.io", (destination / ui.FEEDBACK).read_text())
        self.assertFalse((destination / "local-only").exists())
        for path in (ui.TUI / "src/lib.rs", "codex-rs/Cargo.lock"):
            self.assertEqual((destination / path).read_bytes(), (self.source / path).read_bytes())

    def test_unexpected_feedback_source_blocks_build(self):
        (self.source / ui.FEEDBACK).write_text("changed")
        self.git("add", ".")
        with (patch.object(ui.subprocess, "check_call") as cargo,
              self.assertRaisesRegex(ValueError, "feedback configuration")):
            ui.build(self.source, self.target, self.output)
        cargo.assert_not_called()

    def test_stages_verified_binary_and_licenses(self):
        triple = "x86_64-unknown-linux-gnu"
        config = self.root / "v8-metadata.toml"
        binary = self.target / triple / "release" / ui.BINARY
        binary.parent.mkdir(parents=True)
        binary.write_bytes(b"fixture")
        with (patch.object(ui, "VENDOR", self.vendor), patch.object(ui, "verify_client") as verify,
              patch.object(ui.subprocess, "check_call") as cargo):
            ui.build(self.source, self.target, self.output, triple=triple, cargo_config=config)
            command = cargo.call_args.args[0]
            self.assertIn("--locked", command)
            self.assertEqual(command[command.index("--target") + 1], triple)
            self.assertEqual(command[command.index("--config") + 1], config.resolve())
            self.assertEqual(cargo.call_args.kwargs["cwd"].name, "codex-rs")
            self.assertFalse(cargo.call_args.kwargs["cwd"].exists())
            self.assertEqual(verify.call_args.args[0].name, "kiana-" + ui.BINARY)
        self.assertEqual((self.output / ("kiana-" + ui.BINARY)).read_bytes(), b"fixture")
        for name in ("LICENSE", "NOTICE", "REVISION"):
            self.assertEqual((self.output / f"CODEX-{name}").read_bytes(), (self.vendor / name).read_bytes())

    def test_failed_probe_does_not_replace_existing_client(self):
        binary = self.target / "release" / ui.BINARY
        binary.parent.mkdir(parents=True)
        binary.write_bytes(b"invalid")
        self.output.mkdir()
        existing = self.output / ("kiana-" + ui.BINARY)
        existing.write_bytes(b"installed")
        with (patch.object(ui, "verify_client", side_effect=ValueError("invalid client")),
              patch.object(ui.subprocess, "check_call"), self.assertRaisesRegex(ValueError, "invalid client")):
            ui.build(self.source, self.target, self.output)
        self.assertEqual(existing.read_bytes(), b"installed")

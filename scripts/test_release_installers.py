"""Exercise split archives, alias activation and shell setup with local release bytes."""

import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import tempfile
import unittest

import release

ROOT = Path(__file__).resolve().parents[1]
TAG = "v1.2.3-rc.4"
ARCH = {
    ("Linux", "x86_64"): "linux-x86_64",
    ("Darwin", "arm64"): "macos-aarch64",
    ("Darwin", "x86_64"): "macos-x86_64",
}.get((platform.system(), platform.machine()))


class Fixture:
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.base = Path(directory.name)
        self.dist = self.base / "releases"
        self.home = self.base / "user"
        self.home.mkdir()
        self.root = self.home / "Kiana's CLI ($HOME)"
        self.bin = self.root / "bin"
        self.current = self.root / "releases" / TAG[1:] / "bin"
        self.env = dict(os.environ, HOME=str(self.home), SHELL="/bin/bash",
                        ZDOTDIR=str(self.home), XDG_CONFIG_HOME=str(self.home / ".config"),
                        KIANA_INSTALL_BASE_URL=self.dist.as_uri(), KIANA_INSTALL_ROOT=str(self.root))
        self.env.pop("KIANA_RELEASE_PUBLIC_KEY", None)
        self.archive = release.archive_name(TAG, self.target)
        self.client = release.archive_name(TAG, self.target, codex=True)
        for name in release.artifacts.ARCHIVE_METADATA:
            (self.base / name).write_text(name)
        for name in release.artifacts.BINARIES:
            path = self.base / (name + self.suffix)
            path.write_text('#!/bin/sh\nprintf "%s 1.2.3\\n" "$(basename "$0")"\n')
            path.chmod(0o755)
        release.package(TAG, self.target, self.base, self.base, self.dist)
        sums = {name: hashlib.sha256((self.dist / name).read_bytes()).hexdigest()
                for name in (self.archive, self.client)}
        (self.dist / "SHA256SUMS").write_text("".join(f"{h}  {n}\n" for n, h in sums.items()))
        self.manifest = {"schemaVersion": 1, "version": TAG, "artifacts": sums}

    def run_install(self, *flags, ok=True, piped=False):
        command = self.command.copy()
        data = None
        if piped:
            data = Path(command.pop()).read_bytes()
            command.extend(["-s", "--"])
        result = subprocess.run(command + list(flags), env=self.env, input=data,
                                capture_output=True, timeout=30, cwd=self.base)
        self.assertEqual(result.returncode == 0, ok, result.stdout + result.stderr)
        return result

    def test_default_does_not_fetch_compatibility_asset_then_adds_it_without_replacing_cli(self):
        original = self.dist / self.client
        hidden = original.rename(self.base / self.client)
        self.run_install()
        self.assertFalse((self.current / ("kiana-codex" + self.suffix)).exists())
        cli = self.current / ("kiana" + self.suffix)
        for name in ("kiana-rpc", "kiana-host"):
            self.assertTrue(cli.samefile(self.current / (name + self.suffix)))
        self.run_install(self.with_client, ok=False)
        hidden.rename(original)
        identity = cli.stat().st_ino
        self.run_install(self.with_client)
        self.run_install(self.with_client)
        self.run_install()
        self.assertEqual(cli.stat().st_ino, identity)
        self.assertTrue((self.bin / self.client_command).is_file())
        for name in release.artifacts.CODEX_METADATA:
            self.assertEqual((self.current / name).read_text(), name)
        (self.current / "CODEX-NOTICE").write_text("tampered")
        self.run_install(self.with_client, ok=False)
        self.run_install(self.uninstall)
        self.assertFalse((self.bin / self.client_command).exists())

    def test_tampered_secondary_download_never_activates_a_partial_release(self):
        (self.dist / self.client).write_bytes(b"tamper")
        result = self.run_install(self.with_client, ok=False)
        self.assertIn(b"SHA256 mismatch", result.stderr)
        self.assertFalse(self.bin.exists())

    @unittest.skipUnless(shutil.which("openssl"), "requires OpenSSL 3")
    def test_signature_also_binds_optional_client(self):
        private = self.base / "private.pem"
        subprocess.run(["openssl", "genpkey", "-algorithm", "ED25519", "-out", private], check=True)
        public = subprocess.check_output(["openssl", "pkey", "-in", private, "-pubout", "-outform", "DER"])
        self.env["KIANA_RELEASE_PUBLIC_KEY"] = public[-32:].hex()
        for wrong in (True, False):
            manifest = self.dist / "manifest.json"
            data = json.loads(json.dumps(self.manifest))
            if wrong:
                data["artifacts"][self.client] = "0" * 64
            manifest.write_text(json.dumps(data))
            subprocess.run(["openssl", "pkeyutl", "-sign", "-rawin", "-inkey", private,
                            "-in", manifest, "-out", self.dist / "manifest.json.sig"], check=True)
            result = self.run_install(self.with_client, ok=not wrong)
            if wrong:
                self.assertIn(b"signed release manifest", result.stderr)
                self.assertFalse(self.bin.exists())


@unittest.skipUnless(ARCH and shutil.which("bash"), "requires a supported Unix target")
class UnixInstall(Fixture, unittest.TestCase):
    target = ARCH
    suffix = ""
    command = ["bash", str(ROOT / "scripts" / "install.sh")]
    with_client = "--with-codex"
    client_command = "kiana-codex"
    uninstall = "--uninstall"

    def test_piped_noninteractive_install_without_consent_leaves_shell_alone(self):
        self.run_install(piped=True)
        self.run_install("--no-modify-path", piped=True)
        self.assertFalse((self.home / ".bashrc").exists())
        self.assertFalse((self.home / ".bash_profile").exists())
        self.assertEqual(subprocess.check_output([self.bin / "kiana-rpc", "--version"]), b"kiana-rpc 1.2.3\n")

    def test_startup_files_are_idempotent_and_keep_literal_paths(self):
        for shell, config in [
            ("bash", ".bash_profile" if platform.system() == "Darwin" else ".bashrc"),
            ("zsh", ".zshrc"), ("fish", ".config/fish/config.fish"),
        ]:
            with self.subTest(shell=shell):
                self.env["SHELL"] = "/usr/bin/" + shell
                path = self.home / config
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text("# Existing preferences\n")
                self.run_install("--modify-path", piped=True)
                self.run_install("--modify-path", piped=True)
                contents = path.read_text()
                self.assertTrue(contents.startswith("# Existing preferences"))
                self.assertEqual(contents.count("# Kiana CLI"), 1)
                if command := shutil.which(shell):
                    flags = ["-i", "-c"]
                    if shell == "bash" and platform.system() == "Darwin":
                        flags = ["--noprofile", "--rcfile", str(path), "-i", "-c"]
                    output = subprocess.run([command, *flags, "kiana --version"], env=self.env,
                                            capture_output=True, timeout=15)
                    self.assertIn(b"kiana 1.2.3", output.stdout, output.stderr)

    @unittest.skipUnless(shutil.which("script") and platform.system() == "Linux", "uses util-linux script")
    def test_pipe_prompt_reads_terminal_instead_of_the_remaining_installer(self):
        self.env["INSTALLER"] = str(ROOT / "scripts" / "install.sh")
        result = subprocess.run(["script", "-qec", 'cat "$INSTALLER" | bash', "/dev/null"],
                                input=b"y\n", env=self.env, capture_output=True, timeout=15)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("Kiana CLI", (self.home / ".bashrc").read_text())


@unittest.skipUnless(shutil.which("pwsh"), "requires PowerShell")
class PowerShellInstall(Fixture, unittest.TestCase):
    target = "windows-x86_64"
    suffix = ".exe"
    command = ["pwsh", "-NoProfile", "-NonInteractive", "-File", str(ROOT / "scripts" / "install.ps1")]
    with_client = "-WithCodex"
    client_command = "kiana-codex.cmd"
    uninstall = "-Uninstall"

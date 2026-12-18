"""Exercise promotion without contacting GitHub or reading a developer's signing keys."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
import zipfile

import check_release_artifacts as checks
import release
import release_ci as ci

ROOT = Path(__file__).resolve().parents[1]
TAG = "v0.1.0"
SHA = "b" * 40
REPO = "example/kiana"


class MetadataTests(unittest.TestCase):
    def test_tag_must_be_canonical_and_safe_as_a_path(self):
        self.assertEqual(release.version(TAG + "-rc.2"), "0.1.0")
        for version in ("0.1.0", "v01.1.0", TAG + ".1", TAG + "+build", TAG + "-rc.01",
                        TAG + "-\na", TAG + "-x/../", "v1.1.2-", TAG + "`id`"):
            with self.subTest(tag=version), self.assertRaises(ValueError):
                release.version(version)

    def test_notes_exclude_old_versions_and_ignore_fenced_headings(self):
        example = "## [0.1.0]\n\nTest\n```md\n## example\n```\n\n"
        self.assertEqual(release.changelog(TAG, example + "## [next]\nOther"), example.rstrip() + "\n")
        for text in ("nothing", example * 2, "## [0.1.0]\n\n[foo]: https://example.com"):
            with self.subTest(text=text), self.assertRaises(ValueError):
                release.changelog(TAG, text)

    @unittest.skipIf(sys.version_info < (3, 11), "version checking uses Python 3.11 tomllib")
    def test_real_manifests_and_lockfiles(self):
        import tomllib
        current = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]
        pin, notes = release.metadata(ROOT, "v" + current)
        self.assertRegex(pin, "^[0-9a-f]{40}$")
        self.assertTrue(notes.startswith("## [" + current + "]"))
        with self.assertRaisesRegex(ValueError, "Cargo.toml version"):
            release.metadata(ROOT, "v9876.0.0")

    def test_signing_cannot_silently_fall_back(self):
        for env in ({}, {"SIGNING_POLICY": "github", "KEY_ID": "partial"},
                    {"SIGNING_POLICY": "ed25519", "PUBLIC_KEY": "ff" * 32},
                    {"SIGNING_POLICY": "unknown"}):
            with patch.dict(os.environ, env, clear=True), self.assertRaises(ValueError):
                release.signing_keys()


class DistributionTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name)
        dist = self.dist = root / "dist"
        dist.mkdir()
        context = patch.dict(os.environ, {"SIGNING_POLICY": "github", "KEY_ID": "", "PUBLIC_KEY": "",
                                          "PRIVATE_KEY": ""})
        context.start()
        self.addCleanup(context.stop)
        for name in checks.RELEASE_METADATA:
            (dist / name).write_text(name)
        for name in checks.ARCHIVE_METADATA - checks.RELEASE_METADATA:
            shutil.copyfile(ROOT / "third_party/codex" / name.removeprefix("CODEX-"), root / name)
        for name in checks.BINARIES:
            for suffix in ("", ".exe"):
                exe = root / (name + suffix)
                exe.write_text("executable")
                exe.chmod(0o755)
        for platform in release.PLATFORMS:
            release.package(TAG, platform, root, dist, dist)
        for name in ("install.sh", "install.ps1"):
            shutil.copyfile(ROOT / "scripts" / name, dist / name)
        vsix = dist / "kiana-vscode-0.1.0.vsix"
        with zipfile.ZipFile(vsix, "w") as out:
            out.writestr("extension.vsixmanifest",
                         '<PackageManifest><Metadata><Identity Id="kiana-vscode" Publisher="kiana" '
                         'Version="0.1.0"/></Metadata></PackageManifest>')
            out.writestr("[Content_Types].xml", "<Types/>")
            for source, name in (("extension.js", "extension.js"), ("README.md", "readme.md"),
                                 ("LICENSE", "LICENSE.txt")):
                out.write(ROOT / "desktop" / source, "extension/" + name)
            package = checks.read_json(ROOT / "desktop/package.json")
            package["version"] = "0.1.0"
            out.writestr("extension/package.json", json.dumps(package))
        for name in checks.SBOMS:
            sbom = checks.check_vsix(vsix) if name == checks.VSIX_SBOM else {
                "bomFormat": "CycloneDX", "components": [{"name": "fixture"}],
            }
            (dist / name).write_text(json.dumps(sbom))

    def test_candidate_and_unsigned_policy_are_explicit(self):
        release.seal(TAG, SHA, self.dist)
        self.assertEqual(checks.check_release(self.dist, candidate=True), (4, 1))
        release.verify(TAG, SHA, self.dist, sign=True)
        with self.assertRaises(ValueError):
            checks.check_release(self.dist)
        with self.assertRaises(ValueError):
            release.verify(TAG, "a" * 40, self.dist)
        (self.dist / "manifest.json.sig").write_bytes(bytes(64))
        with self.assertRaises(ValueError):
            release.verify(TAG, SHA, self.dist)

    @unittest.skipUnless(shutil.which("openssl"), "requires OpenSSL 3")
    def test_signature_covers_original_bytes(self):
        key = subprocess.check_output(["openssl", "genpkey", "-algorithm", "ED25519"])
        public = subprocess.check_output(["openssl", "pkey", "-pubout", "-outform", "DER"], input=key)
        os.environ.update(SIGNING_POLICY="ed25519", KEY_ID="fixture", PUBLIC_KEY=public[-32:].hex(),
                          PRIVATE_KEY=key.decode("ascii"))
        release.seal(TAG, SHA, self.dist)
        release.verify(TAG, SHA, self.dist, sign=True)
        self.assertNotIn("PRIVATE_KEY", os.environ)
        release.verify(TAG, SHA, self.dist)
        with (self.dist / "manifest.json").open("ab") as f:
            f.write(b" ")
        with self.assertRaises(subprocess.CalledProcessError):
            release.verify(TAG, SHA, self.dist)

    def test_no_unlisted_file_or_changed_installer(self):
        extra = self.dist / "secret.key"
        extra.write_text("must stay out")
        with self.assertRaisesRegex(ValueError, "secret.key"):
            release.seal(TAG, SHA, self.dist)
        extra.unlink()
        release.seal(TAG, SHA, self.dist)
        (self.dist / "install.ps1").write_text("changed")
        with self.assertRaises(ValueError):
            release.verify(TAG, SHA, self.dist, sign=True)

    def test_retry_compares_existing_digests_and_rejects_unknown_assets(self):
        name = "install.sh"
        row = dict(name=name, state="uploaded", digest="sha256:" + checks.sha256(self.dist / name))
        self.assertEqual(set(ci.missing_assets([row], self.dist)), release.release_files(TAG) - {name})
        for item in (dict(row, name="unexpected"), dict(row, state="open"), dict(row, digest="sha256:0")):
            with self.assertRaises(ValueError):
                ci.missing_assets([item], self.dist)


class PromotionTests(unittest.TestCase):
    def setUp(self):
        context = patch.dict(os.environ, {"GITHUB_REPOSITORY": REPO, "GITHUB_SHA": SHA,
                                         "GITHUB_REF": "refs/tags/" + TAG, "GITHUB_EVENT_NAME": "push"})
        context.start()
        self.addCleanup(context.stop)

    def test_reuse_requires_same_commit_repo_event_branch_and_workflow(self):
        row = dict(path=".github/workflows/release.yml", head_sha=SHA, head_repository={"full_name": REPO},
                   conclusion="success", event="push", id=15, head_branch="release/" + TAG)
        self.assertEqual(ci.trusted_run([row], SHA, "release", "release/" + TAG), "15")
        for invalid in (dict(row, head_sha="a" * 40), dict(row, event="pull_request"),
                        dict(row, head_repository={"full_name": "fork/kiana"}),
                        dict(row, head_branch="master"), dict(row, path="other"), dict(row, conclusion="failure")):
            self.assertFalse(ci.trusted_run([invalid], SHA, "release", "release/" + TAG))

    @patch.object(ci, "gh_git_head", return_value=SHA)
    @patch.object(ci, "tag_commit", return_value=SHA)
    @patch.object(ci, "workflow_runs", return_value=[])
    def test_tag_without_ci_and_publish_from_branch_are_blocked(self, *_):
        with self.assertRaisesRegex(ValueError, "No successful gate-check"):
            ci.resolve()
        with patch.dict(os.environ, {"PUBLISH": "true", "GITHUB_REF": "refs/heads/release/" + TAG}):
            with self.assertRaisesRegex(ValueError, "exact tag"):
                ci.resolve()

    @patch.object(ci, "gh_git_head", return_value=SHA)
    @patch.object(ci, "tag_commit", return_value=SHA)
    @patch.object(ci, "gh")
    def test_draft_is_never_published_after_tag_move_or_asset_mismatch(self, command, ref, _):
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            (dist / "CHANGELOG.md").write_text("Notes")
            draft = dict(tag_name=TAG, id=31, name=f"Kiana {TAG}", draft=True, prerelease=False,
                         body=f"Notes\n\n<!-- kiana-release:{SHA} -->")
            row = dict(name="CHANGELOG.md", digest="sha256:" + checks.sha256(dist / "CHANGELOG.md"), state="uploaded")
            with patch.object(ci, "api", return_value=[dict(draft, draft=False)]), self.assertRaises(ValueError):
                ci.publish(TAG, SHA, dist)
            with patch.object(ci, "api", side_effect=[[draft], [dict(row, digest="sha256:0")]]):
                with self.assertRaises(ValueError):
                    ci.publish(TAG, SHA, dist)
            ref.side_effect = [SHA, "c" * 40]
            with patch.object(ci, "api", side_effect=[[draft], [row], [row]]):
                with self.assertRaisesRegex(ValueError, "moved"):
                    ci.publish(TAG, SHA, dist)
            command.assert_not_called()


if __name__ == "__main__":
    unittest.main()

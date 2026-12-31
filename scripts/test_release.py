"""Exercise promotion without contacting GitHub or reading a developer's signing keys."""

import json
import os
from io import BytesIO
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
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


def write_cloud_archive(path: Path, version: str = "0.1.0") -> None:
    top = path.name.removesuffix(".tar.gz")
    contents = {
        f"{top}/VERSION": f"{version}\n".encode(),
        f"{top}/package.json": json.dumps({
            "name": "kiana-cloud", "private": True, "type": "module", "version": version,
            "scripts": {"deploy:setup": "node scripts/deploy.mjs", "doctor": "node scripts/doctor.mjs"},
            "wranglerVersion": "4.176.0",
        }).encode(),
        f"{top}/wrangler.toml": b'name = "kiana-account"\nmain = "build/index.js"\n',
        f"{top}/README.md": b"# kiana-cloud\n",
        f"{top}/LICENSE": b"MIT License\n",
        f"{top}/NOTICE": b"Attribution https://opencode.ai/\n",
        f"{top}/build/index.js": b"export default {};\n",
        f"{top}/build/index_bg.wasm": b"\0asm",
        f"{top}/scripts/deploy.mjs": b"export {};\n",
        f"{top}/scripts/doctor.mjs": b"export {};\n",
        f"{top}/scripts/wrangler.mjs": b"export {};\n",
        f"{top}/scripts/vapid.mjs": b"export {};\n",
        f"{top}/scripts/node.mjs": b"export {};\n",
        f"{top}/scripts/model-catalog.mjs": b"export {};\n",
        f"{top}/scripts/worker-cpu.mjs": b"export {};\n",
        f"{top}/web/index.html": b"<html></html>\n",
        f"{top}/migrations/0001_init.sql": b"CREATE TABLE t (id TEXT);\n",
    }
    with tarfile.open(path, "w:gz") as archive:
        for member, data in contents.items():
            entry = tarfile.TarInfo(member)
            entry.size = len(data)
            entry.mode = 0o644
            archive.addfile(entry, BytesIO(data))


class MetadataTests(unittest.TestCase):
    def test_external_actions_are_pinned(self):
        # A named step starts with "- name:" and has its own indented "uses:" line.
        for workflow in ("gate-check.yml", "release.yml", "release-auto.yml", "ide.yml"):
            path = ROOT / ".github/workflows" / workflow
            uses = [line.strip().removeprefix("- ") for line in path.read_text().splitlines()]
            actions = [line.split()[1] for line in uses if line.startswith("uses: ")]
            self.assertTrue(actions, workflow)
            for action in actions:
                if not action.startswith("./"):
                    self.assertRegex(action, r"^[^@]+@[0-9a-f]{40}$", workflow)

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
        # An RC may be the only section for the new package version. The prepare
        # step independently requires the exact tag selected for publication.
        source = (ROOT / "CHANGELOG.md").read_text(encoding="utf-8")
        heading = re.search(r"^## \[v?(" + re.escape(current) + r"(?:-[0-9A-Za-z.-]+)?)\]", source, re.M)
        self.assertIsNotNone(heading, f"Missing release notes for {current}")
        pin, notes = release.metadata(ROOT, "v" + heading[1])
        self.assertRegex(pin, "^[0-9a-f]{40}$")
        self.assertTrue(notes.startswith(heading[0]))
        with self.assertRaisesRegex(ValueError, "Cargo.toml version"):
            release.metadata(ROOT, "v9876.0.0")

    def test_packaged_guides_resolve_against_the_exact_release(self):
        repo = "https://github.com/" + REPO
        tag = TAG + "-rc.1"
        base = f"{repo}/blob/{tag}/docs/wiki/"
        guide = f"[SDK]({base}guide.md#example-sdk)"
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "docs/wiki").mkdir(parents=True)
            (root / "docs/outside.md").write_text("# Example SDK\n")
            (root / "docs/wiki/guide.md").write_text("# Example SDK\n")
            for folder in ("desktop", "sdks/typescript", "sdks/python"):
                (root / folder).mkdir(parents=True)
                (root / folder / "README.md").write_text(guide)
            release.check_package_guides(root, repo, tag)
            for broken, reason in (
                (guide.replace(tag, "main"), "link the Wiki"),
                (guide.replace(tag, TAG), "link the Wiki"),
                (guide.replace("guide.md", "other.md"), "missing Wiki page"),
                (guide.replace("guide.md", "%2e%2e/outside.md"), "missing Wiki page"),
                (guide.replace("example-sdk", "missing"), "missing Wiki heading"),
                (f"`{guide}`", "expected a packaged guide"),
            ):
                (root / "sdks/python/README.md").write_text(broken)
                with self.subTest(link=broken), self.assertRaisesRegex(ValueError, reason):
                    release.check_package_guides(root, repo, tag)

    def test_prerelease_needs_its_own_notes_but_not_a_final_release(self):
        candidate = TAG + "-rc.2"
        source = "## [v0.1.0-rc.2]\n\nCandidate only\n"
        self.assertEqual(release.changelog(candidate, source), source)
        with self.assertRaisesRegex(ValueError, "exactly one section"):
            release.changelog(TAG, source)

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
        for platform in release.PLATFORMS:
            if platform.startswith("macos-"):
                debug = root / f"{platform}.dSYM"
                (debug / "Contents/Resources/DWARF").mkdir(parents=True)
                (debug / "Contents/Resources/DWARF/kiana").write_bytes(b"symbols")
            else:
                suffix = ".dwp" if platform.startswith("linux-") else ".pdb"
                debug = root / (platform + suffix)
                debug.write_bytes(b"symbols")
            release.symbols(TAG, platform, f"{SHA}-{platform}", debug, dist)
        for name in ("install.sh", "install.ps1"):
            shutil.copyfile(ROOT / "scripts" / name, dist / name)
        for name in checks.ide_packages(TAG):
            path = dist / name
            path.write_bytes({".deb": b"!<arch>\ndebian-binary", ".exe": b"MZ",
                              ".dmg": b"koly" + bytes(508)}[path.suffix])
            (dist / (name + ".sha256")).write_text(f"{checks.sha256(path)}  {name}\n")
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
        write_cloud_archive(dist / checks.cloud_asset(TAG))
        for name in checks.SBOMS:
            sbom = checks.check_vsix(vsix) if name == checks.VSIX_SBOM else {
                "bomFormat": "CycloneDX", "components": [{"name": "fixture"}],
            }
            (dist / name).write_text(json.dumps(sbom))

    def test_candidate_and_unsigned_policy_are_explicit(self):
        release.seal(TAG, SHA, self.dist)
        self.assertEqual(checks.check_release(self.dist, candidate=True), (8, 1))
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

    def test_private_key_does_not_silently_fall_back_to_github(self):
        release.seal(TAG, SHA, self.dist)
        os.environ["PRIVATE_KEY"] = "unexpected fixture"
        with self.assertRaisesRegex(ValueError, "Unexpected private key"):
            release.verify(TAG, SHA, self.dist, sign=True)
        self.assertNotIn("PRIVATE_KEY", os.environ)
        self.assertFalse((self.dist / "manifest.json.sig").exists())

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

    def test_symbol_archives_carry_the_build_id(self):
        name = next(name for name in release.symbol_assets(TAG) if "linux-x86_64" in name)
        self.assertEqual(
            checks.check_symbol_archive(self.dist / name, version=TAG, build_id=f"{SHA}-linux-x86_64"),
            f"{SHA}-linux-x86_64",
        )
        with self.assertRaisesRegex(ValueError, "BUILD-ID"):
            checks.check_symbol_archive(self.dist / name, version=TAG, build_id="other")

    def test_retry_compares_existing_digests_and_rejects_unknown_assets(self):
        name = "install.sh"
        row = dict(name=name, state="uploaded", digest="sha256:" + checks.sha256(self.dist / name))
        expected = {p.name: "sha256:" + checks.sha256(p) for p in self.dist.iterdir()}
        self.assertEqual(set(ci.missing_assets([row], expected)), release.release_files(TAG) - {name})
        self.assertEqual(set(ci.missing_assets([], expected)), release.release_files(TAG))
        with self.assertRaises(ValueError):
            ci.missing_assets([row, row], expected)
        for item in (dict(row, name="unexpected"), dict(row, state="open"), dict(row, digest="sha256:0")):
            with self.assertRaises(ValueError):
                ci.missing_assets([item], expected)


class WorkspaceReportTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.report = self.root / ci.WORKSPACE_REPORT
        self.report.parent.mkdir(parents=True)
        self.xml = """<testsuites tests="3" skipped="1" errors="0" failures="0" time="600.056">
            <testsuite>
                <testcase name="fast"/>
                <testcase name="ignored"><skipped/></testcase>
            </testsuite>
            <testsuite>
                <testcase name="retried"><flakyFailure/><flakyError/></testcase>
            </testsuite>
        </testsuites>"""
        self.report.write_text(self.xml)

    def test_ci_records_each_case_once_and_preserves_elapsed_milliseconds(self):
        output = self.root / "output"
        with patch.dict(os.environ, {"GITHUB_OUTPUT": str(output)}):
            ci.metrics(self.root)
        self.assertEqual(output.read_text().splitlines(), ["passed=2", "skipped=1", "flaky=1", "duration_ms=600056"])

    def test_missing_truncated_failed_or_inconsistent_results_cannot_certify(self):
        self.report.unlink()
        with self.assertRaises(FileNotFoundError):
            ci.workspace_results(self.root)
        for old, new in (
            ("</testsuites>", ""), ('tests="3"', 'tests="4"'), ('skipped="1"', 'skipped="0"'),
            ('errors="0"', 'errors="1"'), ('failures="0"', 'failures="1"'),
            ("<flakyFailure/>", "<failure/>"), ("<flakyError/>", "<error/>"),
            ("600.056", "-5"), ("600.056", "NaN"),
        ):
            with self.subTest(old=old, new=new), self.assertRaises(ValueError):
                self.report.write_text(self.xml.replace(old, new))
                ci.workspace_results(self.root)
        self.report.write_text('<testsuites tests="1" skipped="1" errors="0" failures="0" time="0">'
                               '<testsuite><testcase><skipped/></testcase></testsuite></testsuites>')
        with self.assertRaisesRegex(ValueError, "no tests ran"):
            ci.workspace_results(self.root)

    @patch.dict(os.environ, {"GITHUB_REPOSITORY": REPO})
    @patch.object(ci.subprocess, "run")
    def test_tag_recomputes_the_record_from_verified_evidence(self, checker):
        path = self.root / "gate-records/G0/run.json"
        path.parent.mkdir(parents=True)
        item = dict(path=ci.WORKSPACE_REPORT, sha256=checks.sha256(self.report))
        record = dict(certification=dict(repository=REPO, run_id=13, workflow="gate-check"),
                      evidence=[item], counts=dict(passed=2, failed=0, skipped=1, flaky=1), duration_ms=600056)
        path.write_text(json.dumps(record))
        ci.evidence(self.root, "13")
        checker.assert_called_once()
        self.assertIn("--require-certified", checker.call_args.args[0])
        with self.assertRaisesRegex(ValueError, "selected CI run"):
            ci.evidence(self.root, "14")
        for changes in (dict(evidence=[]), dict(evidence=[item, item]), dict(duration_ms=0),
                        dict(counts=dict(record["counts"], passed=3)), dict(counts=dict(record["counts"], flaky=0))):
            with self.subTest(changes=changes), self.assertRaisesRegex(ValueError, "G0"):
                path.write_text(json.dumps(dict(record, **changes)))
                ci.evidence(self.root, "13")


class PromotionTests(unittest.TestCase):
    def setUp(self):
        context = patch.dict(os.environ, {"GITHUB_REPOSITORY": REPO, "GITHUB_SHA": SHA,
                                         "GITHUB_REF": "refs/tags/" + TAG, "GITHUB_EVENT_NAME": "push",
                                         "PLATFORM_SIGNING": "false", "PUBLISH": "false"})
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
    def test_promotion_reuses_only_unexpired_matching_candidates(self, *_):
        common = dict(head_sha=SHA, head_repository={"full_name": REPO}, head_branch="release/" + TAG,
                      conclusion="success", event="push")
        runs = [dict(common, path=".github/workflows/gate-check.yml", id=21),
                dict(common, path=".github/workflows/release.yml", id=22)]
        with tempfile.TemporaryDirectory() as directory, patch.object(ci, "workflow_runs", return_value=runs):
            output = Path(directory) / "output"
            with patch.dict(os.environ, {"GITHUB_OUTPUT": str(output)}):
                for signed, expired, expected in (("false", False, "22"), ("false", True, ""), ("true", False, "")):
                    os.environ["PLATFORM_SIGNING"] = signed
                    output.write_text("")
                    artifacts = {"artifacts": [{"name": "release-candidate", "expired": expired},
                                               {"name": "verify-evidence", "expired": False}]}
                    with patch.object(ci, "api", return_value=artifacts):
                        ci.resolve()
                    entries = dict(line.split("=", 1) for line in output.read_text().splitlines())
                    self.assertEqual(entries, dict(sha=SHA, tag=TAG, publish="true", gate="21", candidate=expected))
                os.environ["PLATFORM_SIGNING"] = "typo"
                with self.assertRaisesRegex(ValueError, "KIANA_PLATFORM_SIGNING"):
                    ci.resolve()

    def test_a_green_run_that_skipped_the_tests_cannot_certify_a_release(self):
        row = dict(path=".github/workflows/gate-check.yml", head_sha=SHA, head_repository={"full_name": REPO},
                   conclusion="success", event="push", head_branch="dev")
        records = {"41": [], "42": [{"name": "verify-evidence", "expired": False}],
                   "43": [{"name": "verify-evidence", "expired": True}]}
        with patch.object(ci, "api", lambda path: {"artifacts": records[path.split("/")[2]]}):
            self.assertEqual(ci.full_gate([dict(row, id=41), dict(row, id=43), dict(row, id=42)], SHA), "42")
            self.assertEqual(ci.full_gate([dict(row, id=41), dict(row, id=43)], SHA), "")
            self.assertEqual(ci.full_gate([dict(row, id=42, event="pull_request")], SHA), "")

    @patch.object(ci, "gh_git_head", return_value=SHA)
    @patch.object(ci, "tag_commit", return_value=SHA)
    @patch.object(ci, "workflow_runs", return_value=[])
    def test_tag_without_ci_and_publish_from_branch_are_blocked(self, *_):
        with self.assertRaisesRegex(ValueError, "No successful gate-check"):
            ci.resolve()
        with patch.dict(os.environ, {"PUBLISH": "true", "GITHUB_REF": "refs/heads/release/" + TAG}):
            with self.assertRaisesRegex(ValueError, "exact tag"):
                ci.resolve()

    def draft_fixture(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        dist = Path(folder.name)
        (dist / "CHANGELOG.md").write_text("Notes")
        draft = dict(tag_name=TAG, id=31, name=f"Kiana {TAG}", draft=True, prerelease=False,
                     target_commitish=SHA, body=f"Notes\n\n<!-- kiana-release:{SHA} -->")
        row = dict(name="CHANGELOG.md", digest="sha256:" + checks.sha256(dist / "CHANGELOG.md"), state="uploaded")
        return dist, draft, row

    @patch.object(ci, "gh_git_head", return_value=SHA)
    @patch.object(ci, "tag_commit", return_value=SHA)
    @patch.object(ci, "gh")
    def test_draft_is_never_published_after_tag_move_or_asset_mismatch(self, command, ref, _):
        dist, draft, row = self.draft_fixture()
        with patch.object(ci, "api", return_value=[dict(draft, draft=False)]), self.assertRaises(ValueError):
            ci.publish(TAG, SHA, dist)
        with patch.object(ci, "api", side_effect=[[draft], [dict(row, digest="sha256:0")]]):
            with self.assertRaises(ValueError):
                ci.publish(TAG, SHA, dist)
        for edit in (dict(body="edited"), dict(target_commitish="d" * 40), dict(id=32)):
            with patch.object(ci, "api", side_effect=[[draft], [row], [row], dict(draft, **edit)]):
                with self.subTest(edit=edit), self.assertRaisesRegex(ValueError, "edited"):
                    ci.publish(TAG, SHA, dist)
        ref.side_effect = [SHA, "c" * 40]
        with patch.object(ci, "api", side_effect=[[draft], [row], [row], draft]):
            with self.assertRaisesRegex(ValueError, "moved"):
                ci.publish(TAG, SHA, dist)
        command.assert_not_called()

    @patch.object(ci, "gh_git_head", return_value=SHA)
    @patch.object(ci, "tag_commit", return_value=SHA)
    @patch.object(ci, "gh")
    def test_resume_matching_draft_uploads_only_missing_files(self, command, *_):
        dist, draft, row = self.draft_fixture()
        (dist / "LICENSE").write_text("Terms")
        license_row = dict(name="LICENSE", digest="sha256:" + checks.sha256(dist / "LICENSE"), state="uploaded")
        command.return_value = json.dumps(dict(draft=False, tag_name=TAG, html_url="fixture"))
        with patch.object(ci, "api", side_effect=[[draft], [row], [row, license_row], draft]):
            ci.publish(TAG, SHA, dist)
        self.assertEqual(command.call_count, 2)
        upload, publish = command.call_args_list
        self.assertEqual(upload.args, ("release", "upload", TAG, str(dist / "LICENSE")))
        self.assertIn(f"repos/{REPO}/releases/31", publish.args)
        self.assertIn("draft=false", publish.args)
        self.assertIn("make_latest=true", publish.args)

    @patch.object(ci, "gh_git_head", return_value=SHA)
    @patch.object(ci, "tag_commit", return_value=SHA)
    @patch.object(ci, "gh")
    def test_uploaded_bytes_must_match_the_pre_upload_digest(self, command, *_):
        dist, draft, row = self.draft_fixture()

        def replace_file(*args):
            self.assertEqual(args[:3], ("release", "upload", TAG))
            path = Path(args[3])
            path.write_text("changed during upload")
            row["digest"] = "sha256:" + checks.sha256(path)

        command.side_effect = replace_file
        with patch.object(ci, "api", side_effect=[[draft], [], [row]]):
            with self.assertRaisesRegex(ValueError, "changed GitHub asset"):
                ci.publish(TAG, SHA, dist)
        command.assert_called_once()

    @patch.object(ci, "gh_git_head", return_value=SHA)
    @patch.object(ci, "tag_commit", return_value=SHA)
    @patch.object(ci, "gh")
    @patch.object(ci.time, "sleep")
    def test_delayed_draft_and_upload_visibility_never_repeat_writes(self, sleep, command, *_):
        dist, draft, row = self.draft_fixture()
        command.return_value = json.dumps(dict(draft=False, tag_name=TAG, html_url="fixture"))
        # First the draft, then its uploaded file, are missing from a successful list response.
        with patch.object(ci, "api", side_effect=[[], [], [draft], [], [], [], [row], draft]) as read:
            ci.publish(TAG, SHA, dist)
        self.assertEqual([c.args[0] for c in sleep.call_args_list], [1, 1, 2])
        self.assertEqual([c.args[0] for c in read.call_args_list],
                         ["releases?per_page=100"] * 3 + ["releases/31/assets?per_page=100"] * 4 + ["releases/31"])
        create, upload, publish = command.call_args_list
        self.assertEqual(create.args[:5], ("release", "create", TAG, "--draft", "--verify-tag"))
        self.assertEqual(upload.args, ("release", "upload", TAG, str(dist / "CHANGELOG.md")))
        self.assertEqual(publish.args[:4], ("api", "-X", "PATCH", f"repos/{REPO}/releases/31"))

    @patch.object(ci, "gh_git_head", return_value=SHA)
    @patch.object(ci, "tag_commit", return_value=SHA)
    @patch.object(ci.time, "sleep")
    def test_visibility_timeout_leaves_draft_unpublished(self, sleep, *_):
        dist, draft, _ = self.draft_fixture()
        for initial, operation, reason in (([], "create", "new draft"), ([draft], "upload", "every asset")):
            def list_rows(path):
                return initial if path == "releases?per_page=100" else []

            sleep.reset_mock()
            with self.subTest(operation=operation), patch.object(ci, "gh") as command:
                with patch.object(ci, "api", side_effect=list_rows), self.assertRaisesRegex(ValueError, reason):
                    ci.publish(TAG, SHA, dist)
                self.assertEqual([c.args[0] for c in sleep.call_args_list], [1, 2, 4, 8, 16])
                command.assert_called_once()
                self.assertEqual(command.call_args.args[:3], ("release", operation, TAG))

    @patch.object(ci, "gh_git_head", return_value=SHA)
    @patch.object(ci, "tag_commit", return_value=SHA)
    @patch.object(ci.time, "sleep")
    def test_invalid_responses_end_visibility_wait_immediately(self, sleep, *_):
        dist, draft, row = self.draft_fixture()
        for reads, reason in (
            ([[], [], [draft, dict(draft, id=32)]], "Ambiguous"),
            ([[], [], [dict(draft, body="edited")]], "edited"),
            ([[draft], [], [], [dict(row, digest="sha256:0")]], "changed GitHub asset"),
            ([[draft], [], [], [dict(row, state="open")]], "partial"),
            ([[draft], [], [], ValueError("API unavailable")], "API unavailable"),
        ):
            sleep.reset_mock()
            with self.subTest(reason=reason), patch.object(ci, "gh") as command:
                with patch.object(ci, "api", side_effect=reads), self.assertRaisesRegex(ValueError, reason):
                    ci.publish(TAG, SHA, dist)
                sleep.assert_called_once_with(1)
                command.assert_called_once()
                self.assertEqual(command.call_args.args[0], "release")


if __name__ == "__main__":
    unittest.main()

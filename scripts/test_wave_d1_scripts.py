"""Exercise the Wave D-1 verifiers against valid and invalid fixtures."""

import contextlib
import hashlib
import io
import json
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tomllib
import zipfile
import check_release_artifacts as release
import tempfile
import unittest
from dataclasses import asdict
from pathlib import Path
from unittest.mock import patch

import capability_ledger as ledger
import check_desktop_isolation as desktop
import check_i18n_catalog as i18n
import check_no_approve_in_shell as approvals
import check_work_audit as audit
import check_work_structured_errors as structured
from usability import analyze as usability

ROOT = Path(__file__).resolve().parents[1]
HEAD = "a" * 40
TREE = "b" * 40
IDENTITY = "c" * 64


class FixtureTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)

    def write(self, relative, content):
        path = self.root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content, encoding="utf-8")
        return path

    def write_json(self, relative, result):
        return self.write(relative, json.dumps(result))

    def call(self, main, *args):
        output, errors = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(output), contextlib.redirect_stderr(errors):
            try:
                code = main(list(map(str, args)))
            except SystemExit as error:
                code = error.code
        return code, output.getvalue(), errors.getvalue()


class WorkspaceCoverageTests(unittest.TestCase):
    def test_current_crate_counts_match_workspace_members(self):
        members = list((ROOT / "crates").glob("*/Cargo.toml"))
        for document in ("README.md", "AGENTS.md", "docs/wiki/maintainer/onboarding.md"):
            text = (ROOT / document).read_text(encoding="utf-8")
            # The last START_HERE mention records historical annotation coverage.
            if document == "docs/wiki/maintainer/onboarding.md":
                text = text.split("**覆盖**")[0]
            counts = re.findall(r"(\d+) 个 crate", text)
            self.assertTrue(counts, document)
            self.assertEqual(set(counts), {str(len(members))}, document)

    def test_product_crates_in_clippy_and_nextest_and_certification_record(self):
        workflow = (ROOT / ".github/workflows/gate-check.yml").read_text()
        commands = workflow.replace("\\\n", " ")
        # Once as a step and once in the certified record. A pull request also runs it in an earlier job.
        verify = commands.split("\n  verify:\n", 1)[1].split("\n  check-windows:\n", 1)[0]
        clippy_runs = re.findall(r"cargo clippy(.*?)--no-deps", verify, re.S)
        self.assertEqual(len(clippy_runs), 3)
        self.assertIn("cargo clippy --locked --workspace --lib --bins --no-deps -- -D warnings", verify)
        for run in clippy_runs:
            if "--workspace" in run:
                continue
            for crate in ("tui", "interactive", "coding-agent", "evals", "desktop-core", "host"):
                self.assertIn("-p kiana-" + crate, run)
        all_nextest_runs = re.findall(
            r"cargo nextest run((?:(?!cargo nextest run|--profile ci).)*?)--profile ci",
            commands,
            re.S,
        )
        workspace_nextest_runs = [match for match in all_nextest_runs if "--workspace" in match]
        self.assertEqual(len(workspace_nextest_runs), 2)
        integration_nextest_runs = [match for match in all_nextest_runs if "--tests" in match]
        self.assertEqual(len(integration_nextest_runs), 2)
        workspace = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]
        packages = set()
        integration_packages = set()
        for member in workspace["members"]:
            crate = ROOT / member
            manifest = tomllib.loads((crate / "Cargo.toml").read_text(encoding="utf-8"))
            package = manifest["package"]
            name = package["name"]
            packages.add(name)
            tests = crate / "tests"
            discovered_tests = any(path.is_file() for path in tests.glob("*.rs")) or any(
                path.is_file() for path in tests.glob("*/main.rs")
            )
            if manifest.get("test") or (package.get("autotests", True) and discovered_tests):
                integration_packages.add(name)
        for run in integration_nextest_runs:
            selected = re.findall(r"-p\s+([\w-]+)", run)
            self.assertLessEqual(integration_packages, set(selected))
            self.assertLessEqual(set(selected), packages)
            self.assertCountEqual(selected, set(selected))
        self.assertEqual(
            workflow.count('RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --no-deps'),
            2,
        )
        self.assertIn("--evidence evidence/CI/rustdoc.log", workflow)
        self.assertIn("python3 scripts/check_cpo_redlines.py --strict", workflow)
        self.assertIn("cargo deny check advisories licenses bans sources", workflow)
        self.assertIn("run: cargo audit", workflow)

    def test_one_round_reports_every_problem_but_certifies_only_a_clean_run(self):
        workflow = (ROOT / ".github/workflows/gate-check.yml").read_text(encoding="utf-8")
        verify = workflow.split("\n  verify:\n", 1)[1].split("\n  check-windows:\n", 1)[0]
        steps = {step.split("\n", 1)[0]: step for step in re.split(r"\n      - (?:name: )?", verify)[1:]}
        checks = [name for name, step in steps.items() if "| tee artifacts/gates/kiana-v1/evidence" in step.replace("\\\n", " ")
                  or "cargo " in step.split("VERIFY_COMMAND", 1)[0]]
        self.assertGreater(len(checks), 8)
        for name in checks:
            if name != "Format check":
                self.assertIn("if: ${{ !cancelled() && ", steps[name], f"前一步失败时“{name}”不会跑")
        for name in ("Write a CI-bound gate record (G0)", "Verify the G0 certification and recompute results as the tag workflow will"):
            self.assertNotIn("        if: ", steps[name], f"有检查没过时也会写“{name}”")

    def test_failed_compile_or_build_blocks_tests_and_preserves_evidence(self):
        workflow = (ROOT / ".github/workflows/gate-check.yml").read_text(encoding="utf-8")
        verify = workflow.split("\n  verify:\n", 1)[1].split("\n  check-windows:\n", 1)[0]
        steps = {step.split("\n", 1)[0]: step for step in re.split(r"\n      - name: ", verify)[1:]}
        for name in ("Workspace unit tests (all 29 crates)", "Workspace integration tests (all 29 crates)",
                     "Product smoke E2E (real binary + local mock provider)"):
            self.assertIn("steps.compile.outcome == 'success'", steps[name])
            self.assertIn("steps.test_programs.outcome == 'success'", steps[name])
            self.assertIn("!cancelled()", steps[name])
        integration = steps["Workspace integration tests (all 29 crates)"]
        self.assertIn("steps.workspace_lib.outcome == 'failure'", integration)
        self.assertIn("nextest-lib.xml", integration)
        self.assertIn("nextest.xml", integration)
        diagnostic = steps["Collect pending protocol snapshots after a protocol test failure"]
        self.assertIn("steps.workspace.outcome == 'failure'", diagnostic)
        self.assertIn("exit \"$snapshot_status\"", diagnostic)
        clippy = steps["Clippy check (workspace libraries and binaries)"]
        self.assertIn("-- -D warnings", clippy)
        self.assertIn('exit "$clippy_status"', clippy)
        self.assertNotIn("continue-on-error", verify)

    def test_ci_and_release_verify_the_packaged_extension(self):
        for file in ("gate-check.yml", "release.yml"):
            with self.subTest(workflow=file):
                workflow = (ROOT / ".github/workflows" / file).read_text()
                self.assertIn("npm --prefix desktop test", workflow)
                self.assertIn("vsce package --no-dependencies", workflow)
                self.assertIn("check_release_artifacts.py --vsix kiana-vscode-*.vsix", workflow)
                self.assertIn("path: desktop/kiana-vscode-*.vsix", workflow)
                self.assertNotIn("desktop/src-tauri", workflow)
                self.assertNotIn("desktop/ui/", workflow)
        release_workflow = (ROOT / ".github/workflows/release.yml").read_text()
        self.assertIn("needs: [prepare, build, desktop, ide, cloud]", release_workflow)
        self.assertIn("uses: ./.github/workflows/ide.yml", release_workflow)
        self.assertIn("pattern: kiana-ide-package-*", release_workflow)
        self.assertEqual(release_workflow.count("name: release-vscode"), 2)
        self.assertIn("--write-vsix-sbom", release_workflow)
        self.assertIn("check_release_artifacts.py --dir dist", release_workflow)


class ReleaseTests(FixtureTests):
    def test_release_workflow_packages_native_clients(self):
        workflow = (ROOT / ".github/workflows/release.yml").read_text()
        self.assertIn("scripts/release.py package", workflow)
        self.assertIn("scripts/release.py symbols", workflow)
        script = ROOT / "scripts/release.py"
        for platform in ("linux-x86_64", "macos-aarch64", "macos-x86_64", "windows-x86_64"):
            with self.subTest(platform=platform):
                windows = platform.startswith("windows-")
                archive = "zip" if windows else "tar.gz"
                root = self.root / platform
                output = root / "target/native/release"
                output.mkdir(parents=True)
                notes = root / "release-notes"
                notes.mkdir()
                for name in release.RELEASE_METADATA:
                    (notes / name).write_text(name)
                for name in ("LICENSE", "NOTICE", "REVISION"):
                    shutil.copyfile(ROOT / "third_party/codex" / name, output / f"CODEX-{name}")
                for name in release.BINARIES:
                    program = output / (name + (".exe" if windows else ""))
                    program.write_text(name)
                    program.chmod(0o755)
                subprocess.run([sys.executable, "-B", script, "package", "--tag", "v1.0.0",
                                "--binaries", output, "--platform", platform], cwd=root, check=True)
                release.check_archive_contents(root / "dist" / f"kiana-v1.0.0-{platform}.{archive}")

                release.check_archive_contents(root / "dist" / f"kiana-codex-v1.0.0-{platform}.{archive}")

                build_id = f"{HEAD[:12]}-{platform}"
                if platform.startswith("macos-"):
                    debug = root / "kiana.dSYM"
                    (debug / "Contents/Resources/DWARF").mkdir(parents=True)
                    (debug / "Contents/Resources/DWARF/kiana").write_bytes(b"symbols")
                else:
                    debug = root / ("kiana.dwp" if platform.startswith("linux-") else "kiana.pdb")
                    debug.write_bytes(b"symbols")
                subprocess.run([sys.executable, "-B", script, "symbols", "--tag", "v1.0.0",
                                "--platform", platform, "--build-id", build_id, "--debug", debug],
                               cwd=root, check=True)
                self.assertEqual(
                    release.check_symbol_archive(
                        root / "dist" / f"kiana-v1.0.0-{platform}.symbols.{archive}",
                        version="v1.0.0", build_id=build_id),
                    build_id,
                )
                if not windows:
                    with tarfile.open(root / "dist" / f"kiana-v1.0.0-{platform}.symbols.tar.gz") as bundle:
                        for member in bundle.getmembers():
                            self.assertEqual((member.uid, member.gid), (0, 0))

    def test_archive_requires_one_executable_and_the_matching_metadata(self):
        for windows in (False, True):
            for codex in (False, True):
                stem = "kiana-codex-stage" if codex else "kiana-stage"
                archive = self.root / (stem + (".zip" if windows else ".tar.gz"))
                binary = ("kiana-codex" if codex else "kiana") + (".exe" if windows else "")
                contents = {key: b"text" for key in release.RELEASE_METADATA}
                if codex:
                    contents.update({key: b"text" for key in release.CODEX_METADATA})
                else:
                    contents[release.MULTICALL_MARKER] = release.MULTICALL_FORMAT
                contents[binary] = b"binary"
                for missing in (None, *contents):
                    names = {k: v for k, v in contents.items() if k != missing}
                    if windows:
                        with zipfile.ZipFile(archive, "w") as out:
                            for name, data in names.items():
                                out.writestr(f"{stem}/{name}", data)
                    else:
                        with tarfile.open(archive, "w:gz") as out:
                            for name, data in names.items():
                                entry = tarfile.TarInfo(f"{stem}/{name}")
                                entry.mode = 0o755 if name == binary else 0o644
                                entry.size = len(data)
                                out.addfile(entry, io.BytesIO(data))
                    with self.subTest(windows=windows, codex=codex, missing=missing):
                        if missing is None:
                            release.check_archive_contents(archive)
                        else:
                            with self.assertRaises(ValueError):
                                release.check_archive_contents(archive)


class AuditTests(FixtureTests):
    @staticmethod
    def bundle(payload):
        canonical = json.dumps(payload, sort_keys=True, separators=(",", ":"), ensure_ascii=False)
        return {"bundleVersion": 1, "digest": hashlib.sha256(canonical.encode()).hexdigest(), "payload": payload}

    def test_canonical_digest_recurses_with_lexical_keys_and_unicode(self):
        payload = {"z": [{"2": "二", "10": "十", "a": 1}], "a": True}
        canonical = '{"a":true,"z":[{"10":"十","2":"二","a":1}]}'
        bundle = self.bundle(payload)
        self.assertEqual(bundle["digest"], hashlib.sha256(canonical.encode()).hexdigest())
        path = self.write_json("audit.json", bundle)
        code, output, _ = self.call(audit.main, "--json", path)
        self.assertEqual((code, json.loads(output)), (0, {"ok": True, "errors": []}))

    def test_rejects_tamper_version_missing_nonobject_and_duplicate_key(self):
        bundle = self.bundle({"work": "example"})
        for bad, label in [
            ({**bundle, "digest": "0" * 64}, "digest_mismatch"),
            ({**bundle, "bundleVersion": 2}, "unsupported_version"),
            ({**bundle, "bundleVersion": True}, "unsupported_version"),
            ({"bundleVersion": 1}, "missing_payload"),
            ({**bundle, "payload": "{"}, "payload_invalid"),
            ({**bundle, "extra": 1}, "unexpected_envelope_fields"),
        ]:
            with self.subTest(label=label):
                code, output, _ = self.call(audit.main, "--json", self.write_json("bad.json", bad))
                self.assertEqual(code, 1)
                self.assertIn(label, json.loads(output)["errors"])
        path = self.write("duplicate.json", '{"payload":{},"payload":{}}')
        self.assertEqual(self.call(audit.main, path)[0], 1)
        self.assertEqual(self.call(audit.main, self.root)[0], 2)
        self.assertEqual(self.call(audit.main, self.root / "missing")[0], 2)

    def test_secret_patterns_in_values_and_keys_are_never_echoed(self):
        for secret in ("sk-test123", "ghp_test123", "Bearer abc.def", "password=not-for-logs"):
            for payload in ({"nested": [secret]}, {secret: "value"}):
                with self.subTest(secret_type=secret.split()[0]):
                    code, output, errors = self.call(audit.main, self.write_json("audit.json", self.bundle(payload)))
                    self.assertEqual(code, 1)
                    self.assertIn("secret_leak", output)
                    self.assertNotIn(secret, output + errors)
        self.assertEqual(audit.validate(self.bundle({"password": "[REDACTED]"})), [])
        self.assertEqual(audit.validate(self.bundle({"password": "unredacted"})), ["secret_leak"])


class RepositoryVerifierTests(FixtureTests):
    def test_cli_catalog_placeholders_duplicates_and_empty_values(self):
        en = {"locale": "en", "strict": False, "strings": {"key": "{{number}} {{name}}", "other": "Other"}}
        zh = {"locale": "zh", "strict": True, "strings": {"key": "{{name}} {{number}}", "other": "其他"}}
        self.write_json(f"{i18n.LOCALES}/en.json", en)
        path = self.write_json(f"{i18n.LOCALES}/zh.json", zh)
        self.assertEqual(i18n.check(self.root), [])
        zh["strings"] = {"key": "{{name}} {{number}} {{number}}", "other": ""}
        path.write_text(json.dumps(zh), encoding="utf-8")
        self.assertIn("placeholder mismatch", "\n".join(i18n.check(self.root)))
        self.assertIn("nonempty", "\n".join(i18n.check(self.root)))
        path.write_text('{"locale":"zh","strict":true,"strings":{"key":"甲","key":"乙"}}', encoding="utf-8")
        self.assertEqual(self.call(i18n.main, "--root", self.root)[0], 1)

    def test_cli_catalog_key_parity(self):
        self.write_json(f"{i18n.LOCALES}/en.json", {"locale": "en", "strict": False, "strings": {"one": "One"}})
        self.write_json(f"{i18n.LOCALES}/zh.json", {"locale": "zh", "strict": True, "strings": {"two": "二"}})
        self.assertEqual(i18n.check(self.root), ["one missing from zh", "two missing from en"])

    def test_error_contract_detects_manifest_and_rust_drift(self):
        source = (ROOT / structured.ERRORS).read_text(encoding="utf-8")
        path = self.write(structured.ERRORS, source)
        manifest = json.loads((ROOT / "protocol/manifest.json").read_text(encoding="utf-8"))
        self.write_json("protocol/manifest.json", manifest)
        self.assertEqual(structured.check(self.root), [])
        manifest["error_codes"].append("E_UNMAPPED")
        del manifest["types"]["UiError"]["properties"]["trace_id"]
        self.write_json("protocol/manifest.json", manifest)
        path.write_text(source.replace("pub reason: String,", "pub reason: u64,"), encoding="utf-8")
        errors = "\n".join(structured.check(self.root))
        self.assertIn("error_codes differs", errors)
        self.assertIn("manifest UiError field names", errors)
        self.assertIn("Rust UiError field names", errors)

    def test_approval_scanner_covers_shell_and_desktop(self):
        self.write("scripts/verify.sh", "#!/bin/bash\nkiana work check\n")
        self.assertEqual(approvals.check(self.root), [])
        self.write("scripts/verify.sh", "#!/bin/bash\nkiana --auto-approve\n")
        self.write("protocol/tests/e2e/support.sh", "decision=allow_once\n")
        self.write("desktop/extension.js", "finishWorkVerification()")
        self.write("desktop/scripts/check", "#!/bin/bash\nkiana --bypass-approvals")
        self.assertEqual(len(approvals.check(self.root)), 4)

    def test_desktop_isolation_checks_root_manifest_lock_exclusion_and_sources(self):
        toml = self.write("Cargo.toml", '[workspace]\nexclude = ["desktop"]\n# tauri\n')
        lock = self.write("Cargo.lock", '[[package]]\nname = "another-crate"\n')
        self.write("desktop/ui/src/index.ts", "export const title = 'Work';")
        self.assertEqual(desktop.check(self.root), [])
        toml.write_text('[workspace]\n[package]\nexclude = ["desktop"]\n[dependencies]\nbridge = { package = "tauri" }\n')
        lock.write_text('[[package]]\nname = "tauri-runtime"\n')
        self.write("desktop/ui/src/bypass.ts", "finish_work_verification()")
        self.assertEqual(len(desktop.check(self.root)), 4)
        toml.write_text('[workspace]\nexclude = ["desktop"]\nmembers = ["desktop/src-tauri"]\n')
        lock.write_text('[[package]]\nname = "kiana-tauri"\n')
        errors = "\n".join(desktop.check(self.root))
        self.assertIn("Cargo.toml: root Tauri reference", errors)
        self.assertIn("Cargo.lock: root Tauri reference", errors)

    def test_desktop_metadata_checks_transitive_crates(self):
        self.write("Cargo.toml", "[workspace]\n")
        self.write("Cargo.lock", "")
        result = subprocess.CompletedProcess([], 0, '{"packages":[{"name":"tauri-runtime"}]}', "")
        with patch.object(desktop.subprocess, "run", return_value=result) as run:
            self.assertEqual(desktop.check(self.root, metadata=True), ["cargo metadata: root Tauri dependency"])
        self.assertEqual(run.call_args.args[0][1:6],
                         ["metadata", "--locked", "--offline", "--filter-platform", "x86_64-unknown-linux-gnu"])


class LedgerTests(FixtureTests):
    def setUp(self):
        super().setUp()
        self.entry = ledger.CapabilityEntry("entry", "Work check", [], [],
            [{"kind": "e2e_case", "id": "work-check", "command": "verify"}], [], ["current", "old"])
        self.registry = {
            "current": {"kind": "entry", "commit": HEAD, "identity_digest": IDENTITY,
                        "executed": True, "entry_id": "work-check", "exit_code": 0},
            "old": {"kind": "entry", "commit": "d" * 40, "identity_digest": IDENTITY,
                    "executed": True, "entry_id": "work-check", "exit_code": 0},
        }
        git = patch.object(ledger, "current_git_state", return_value=(HEAD, TREE, False))
        git.start()
        self.addCleanup(git.stop)

    def state(self):
        return ledger.derive_status(self.entry, HEAD, IDENTITY, 20, evidence=self.registry, head_tree=TREE)

    def event(self, previous, target):
        return {"at_ms": 10, "entry": "entry", "from": previous, "to": target,
                "reason": "reviewed execution", "actor": "reviewer"}

    def test_status_transitions_entry_history_expiry_and_identity(self):
        self.assertEqual(self.state(), "EntryVerified")
        self.entry.accepted = "old"
        self.assertEqual(self.state(), "Stale")
        self.entry.accepted = "current"
        self.registry["current"]["identity_digest"] = "e" * 64
        self.assertEqual(self.state(), "Stale")
        self.registry["current"]["identity_digest"] = IDENTITY
        self.entry.expires_at = 20
        self.assertEqual(self.state(), "Stale")
        self.entry.expires_at = None
        self.entry.accepted = None
        self.entry.evidence = []
        self.entry.history = ["old"]
        self.assertEqual(self.state(), "Stale")
        self.entry.history.clear()
        self.assertEqual(self.state(), "Unverified")

    def test_gate_certified_only_after_accepted_verified_ci_record(self):
        from test_check_gate_records import GateRecordTests

        fixture = GateRecordTests()
        fixture.setUp()
        self.addCleanup(fixture.doCleanups)
        _, record = fixture.v2_record()
        self.registry["gate"] = {"kind": "gate", "commit": HEAD, "identity_digest": IDENTITY, "record": record}
        self.entry.evidence.append("gate")
        self.assertEqual(self.state(), "EntryVerified")
        self.entry.accepted = "gate"
        self.assertEqual(self.state(), "GateCertified")
        record["certification"] = {"kind": "local"}
        self.assertEqual(self.state(), "Unverified")

    def test_append_rejects_old_alias_and_renders_deterministically(self):
        path = self.write_json("source.json", {
            "schema": ledger.SCHEMA, "entries": [asdict(self.entry)],
            "evidence": self.registry, "events": [],
        })
        identity = ("--identity-digest", IDENTITY)
        first = self.root / "first.json"
        second = self.root / "second.json"
        self.assertEqual(self.call(ledger.main, "--render", first, "--source", path, *identity)[0], 0)
        self.assertEqual(self.call(ledger.main, "--render", second, "--source", path, *identity)[0], 0)
        self.assertEqual(first.read_bytes(), second.read_bytes())
        original = first.read_bytes()
        code, _, errors = self.call(ledger.main, "--append-event", json.dumps(self.event(None, "old")),
                                    "--source", first, *identity)
        self.assertEqual(code, 1)
        self.assertIn("Stale", errors)
        self.assertEqual(first.read_bytes(), original)
        event = self.event(None, "current")
        self.assertEqual(self.call(ledger.main, "--append-event", json.dumps(event),
                                   "--source", first, *identity)[0], 0)
        self.assertEqual(self.call(ledger.main, "--check", first, *identity)[0], 0)
        data = json.loads(first.read_text())
        self.assertEqual(data["events"], [event])
        self.assertEqual(data["entries"][0]["accepted"], "current")
        data["entries"][0]["accepted"] = "old"
        first.write_text(json.dumps(data))
        self.assertEqual(self.call(ledger.main, "--check", first, *identity)[0], 1)

    def test_render_and_multi_entry_append_succeed_after_head_advances(self):
        other = ledger.CapabilityEntry("other", "Other check", [], [],
            [{"kind": "e2e_case", "id": "work-check", "command": "verify"}], [], ["current", "old"])
        self.entry.accepted = "old"
        path = self.write_json("source.json", {
            "schema": ledger.SCHEMA,
            "entries": [asdict(self.entry), asdict(other)],
            "evidence": self.registry,
            "events": [self.event(None, "old")],
        })
        identity = ("--identity-digest", IDENTITY)
        rendered = self.root / "rendered.json"
        self.assertEqual(self.call(ledger.main, "--render", rendered, "--source", path, *identity)[0], 0)
        data = json.loads(rendered.read_text())
        self.assertEqual(data["entries"][0]["status"], "Stale")
        # 即使已有条目因 HEAD 推进进入 Stale，向另一个条目追加有效新证据事件仍应成功。
        promote_other = {"at_ms": 20, "entry": "other", "from": None, "to": "current",
                         "reason": "fresh execution", "actor": "reviewer"}
        self.assertEqual(
            self.call(ledger.main, "--append-event", json.dumps(promote_other),
                      "--source", rendered, *identity)[0],
            0,
        )
        updated = json.loads(rendered.read_text())
        self.assertEqual(updated["entries"][1]["accepted"], "current")
        self.assertEqual(updated["entries"][1]["status"], "EntryVerified")


class UsabilityTests(FixtureTests):
    def test_json_and_csv_produce_same_deterministic_summary(self):
        tasks = [
            {"task_id": "first", "completed": True, "time_seconds": 10, "errors": 0},
            {"task_id": "second", "completed": False, "time_seconds": 30, "errors": 2},
        ]
        answers = [5, 1] * 5
        path = self.write_json("sessions.json", {"sessions": [
            {"participant_id": "p1", "surface": "tui", "tasks": tasks, "sus": answers},
        ]})
        header = "participant_id,surface,task_id,completed,time_seconds,errors,"
        csv = self.write("sessions.csv", header + ",".join(f"sus_{i}" for i in range(1, 11))
                         + "\np1,tui,first,true,10,0," + ",".join(map(str, answers))
                         + "\np1,tui,second,false,30,2," + "," * 9 + "\n")
        code, output, errors = self.call(usability.main, path)
        self.assertEqual(code, 0, errors)
        self.assertEqual(output, self.call(usability.main, csv)[1])
        summary = json.loads(output)["tui"]
        self.assertEqual(summary["task_completion"]["rate"], 0.5)
        self.assertEqual(summary["task_error"]["rate"], 0.5)
        self.assertEqual(summary["time_on_task_seconds"], {"n": 2, "median": 20, "p90": 30})
        self.assertEqual(summary["sus"]["mean"], 100)
        target = self.root / "summary.md"
        self.assertEqual(self.call(usability.main, path, "--format", "markdown", "--out", target)[0], 0)
        self.assertIn("| tui |", target.read_text())

    def test_invalid_sus_and_nonfinite_timing_fail_cleanly(self):
        self.assertEqual(usability.sus_score([3] * 10), 50)
        for answers in ([5] * 9, [0, 5] * 5):
            with self.assertRaises(ValueError):
                usability.sus_score(answers)
        task = {"task_id": "one", "completed": True, "time_seconds": "nan", "errors": 0}
        path = self.write_json("bad.json", {"participant_id": "x", "surface": "cli", "tasks": [task]})
        self.assertEqual(self.call(usability.main, path)[0], 1)


def workflow_lines(source):
    """Read the template's YAML subset and extract its literal run scalars."""
    levels = []
    shell_blocks = []
    block_indent = None
    for line in source.splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        indent = len(line) - len(line.lstrip(" "))
        if block_indent is not None:
            if indent >= block_indent:
                shell_blocks[-1].append(line[block_indent:])
                continue
            block_indent = None
        match = re.fullmatch(r"(?:- )?([A-Za-z_][\w-]*):(?: (.*))?", line.strip())
        if not match or indent % 2:
            raise ValueError(f"invalid workflow mapping: {line}")
        key, value = match.groups()
        if indent > 0 and (not levels or indent > levels[-1][0] + 2):
            raise ValueError(f"invalid YAML indentation: {line}")
        while levels and levels[-1][0] >= indent:
            levels.pop()
        if indent and (not levels or (levels[-1][1] and not levels[-1][2])):
            raise ValueError(f"unexpected YAML child: {line}")
        item = line.lstrip().startswith("- ")
        levels.append((indent, value, item))
        if value == "|":
            if key != "run":
                raise ValueError("unexpected block scalar")
            shell_blocks.append([])
            block_indent = indent + 2
        if value and value.startswith("[") and not re.fullmatch(r"\[[\w ,\-]+\]", value):
            raise ValueError("malformed YAML sequence")
    return ["\n".join(block) for block in shell_blocks]


class WorkflowTests(unittest.TestCase):
    def test_workflow_yaml_subset_and_release_contract(self):
        source = (ROOT / "examples/ci/work-gate.yml").read_text(encoding="utf-8")
        blocks = workflow_lines(source)
        self.assertEqual(len(blocks), 4)
        self.assertRegex(source, r"(?m)^permissions:\n  contents: read$")
        self.assertNotIn("pull_request_target", source)
        uses = re.findall(r"\buses: ([^\s]+)", source)
        self.assertEqual(len(uses), 2)
        for action in uses:
            self.assertRegex(action, r"^[\w/-]+@[a-f0-9]{40}$")
        gate, audit_block = blocks[1:3]
        self.assertIn("git status --porcelain=v1 --untracked-files=normal --ignore-submodules=none", gate)
        self.assertIn("kiana doctor --strict --json", gate)
        self.assertIn('kiana work check "$WORK_ID" --ci', gate)
        self.assertNotIn("--ci --json", gate)
        self.assertIn("kiana work audit", audit_block)
        self.assertIn("scripts/check_work_audit.py", audit_block)
        self.assertIn("always() && steps.audit.outcome == 'success'", source)
        for code in range(7):
            self.assertRegex(gate, rf"(?m)^  {code}\)")
        if shutil.which("bash"):
            for block in blocks:
                subprocess.run(["bash", "-n"], input=block, text=True, check=True)

    @unittest.skipUnless(shutil.which("bash"), "Bash is required to exercise workflow commands")
    def test_workflow_gate_routes_every_cli_exit_code(self):
        source = (ROOT / "examples/ci/work-gate.yml").read_text(encoding="utf-8")
        gate = workflow_lines(source)[1]
        commands = """git() { return 0; }
kiana() {
    case "$1" in
        doctor) return 0 ;;
        work) return "$CHECK_EXIT" ;;
        *) return 99 ;;
    esac
}
"""
        labels = {
            1: "criteria failed", 2: "could not be verified", 3: "session is busy",
            4: "was not found", 5: "Invalid Work check arguments", 6: "I/O failure",
            7: "Unexpected Work check exit code",
        }
        for check_exit in range(8):
            with self.subTest(check_exit=check_exit):
                result = subprocess.run(["bash", "-e", "-o", "pipefail"], input=commands + gate,
                    text=True, capture_output=True,
                    env={**os.environ, "WORK_ID": "test-id", "CHECK_EXIT": str(check_exit)})
                self.assertEqual(result.returncode, int(check_exit != 0), result.stderr)
                if check_exit:
                    self.assertIn(labels[check_exit], result.stdout)

    def test_yaml_subset_rejects_bad_indentation_and_flow_sequence(self):
        for source in ("jobs:\n    work-gate: value", "jobs:\n  invalid: [one, two"):
            with self.assertRaises(ValueError):
                workflow_lines(source)


if __name__ == "__main__":
    unittest.main()

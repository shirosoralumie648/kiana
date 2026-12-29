"""Decide what CI runs in a small repository with real history, and read the real workflows."""

import contextlib
import io
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import unittest
from unittest import mock

import ci_scope
import devloop
import gate_status

WORKFLOWS = devloop.ROOT / ".github/workflows"
PUSH = ("gate-check.yml", "push", "refs/heads/dev")


class Scope(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        # An inherited GIT_DIR would aim every command below at the real repository.
        outside = {name: value for name, value in os.environ.items() if not name.startswith("GIT_")}
        self.green = []
        for change in (mock.patch.dict(os.environ, outside, clear=True),
                       mock.patch.object(gate_status, "api", self.api)):
            change.start()
            self.addCleanup(change.stop)
        self.git("init", "-q", "-b", "dev")
        self.start = self.commit({"src/main.rs": "fn main() {}", "docs/a.md": "a", "docs/read.md": "r",
                                  "docs/named.md": "n", "README.md": "top", "crates/x/README.md": "x",
                                  "crates/x/src/lib.rs": '#![doc = include_str!("../README.md")]\n// see docs/named.md\n',
                                  "crates/x/tests/t.rs": 'const T: &str = include_str!("../../../docs/read.md");\n'})
        self.green = [self.start]

    def git(self, *args):
        return subprocess.run(["git", "-C", self.root, "-c", "user.name=t", "-c", "user.email=t@example.com", *args],
                              capture_output=True, encoding="utf-8", check=True).stdout.strip()

    def commit(self, files):
        for name, text in files.items():
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding="utf-8")
        self.git("add", "-A")
        self.git("commit", "-q", "-m", "c")
        return self.git("rev-parse", "HEAD")

    def api(self, path):
        self.asked = path
        return self.green if self.green is None else {"workflow_runs": [dict(head_sha=sha) for sha in self.green]}

    def full(self, *event):
        return ci_scope.decide(*(event or PUSH), root=self.root)[0]

    def test_documents_skip_the_program_checks(self):
        self.commit({"docs/a.md": "b", "docs/new.md": "n", "README.md": "new", "AGENTS.md": "rules"})
        self.assertFalse(self.full())
        self.assertIn("workflows/gate-check.yml/runs?branch=dev&event=push&status=success", self.asked)

    def test_anything_else_runs_everything(self):
        for name in ("src/main.rs", "CHANGELOG.md", "crates/x/README.md", "scripts/ci_scope.py",
                     ".github/workflows/gate-check.yml", "crates/x/src/prompt.md"):
            with self.subTest(name=name):
                self.git("reset", "-q", "--hard", self.start)
                self.commit({"docs/a.md": "b", name: "changed"})
                self.assertTrue(self.full())

    def test_a_moved_program_file_is_not_a_document(self):
        self.git("mv", "src/main.rs", "docs/main.md")
        self.commit({})
        self.assertTrue(self.full())

    def test_a_document_read_by_a_test_runs_everything_and_a_mention_in_a_comment_does_not(self):
        self.commit({"docs/named.md": "changed"})
        self.assertFalse(self.full())
        self.commit({"docs/read.md": "changed"})
        self.assertTrue(self.full())
        self.assertEqual(ci_scope.readers("docs/read.md", self.root), ["crates/x/tests/t.rs"])

    def test_the_front_page_counts_only_when_the_path_leads_to_it(self):
        self.assertEqual(ci_scope.readers("README.md", self.root), [])
        self.commit({"crates/x/src/top.rs": 'const T: &str = include_str!("../../../README.md");\n'})
        self.assertEqual(ci_scope.readers("README.md", self.root), ["crates/x/src/top.rs"])

    def test_a_document_commit_cannot_hide_an_unchecked_program_change(self):
        self.commit({"src/main.rs": "broken"})
        self.commit({"docs/a.md": "b"})
        self.assertTrue(self.full())

    def test_a_result_from_another_history_or_none_at_all_is_not_used(self):
        self.commit({"docs/a.md": "b"})
        for green in (["f" * 40], [], None):
            with self.subTest(green=green):
                self.green = green
                self.assertTrue(self.full())

    def test_release_branches_and_manual_runs_always_run_everything(self):
        self.commit({"docs/a.md": "b"})
        for event, ref in (("push", "refs/heads/release/v1.0.0"), ("push", "refs/tags/v1.0.0"),
                           ("workflow_dispatch", "refs/heads/dev")):
            with self.subTest(event=event, ref=ref):
                self.assertTrue(self.full("ide.yml", event, ref))

    def test_a_pull_request_is_compared_with_its_base(self):
        for name, full in (("docs/a.md", False), ("src/main.rs", True)):
            with self.subTest(name=name):
                self.git("checkout", "-q", "-B", "dev", self.start)
                self.git("checkout", "-q", "-B", "task")
                self.commit({name: "changed"})
                self.git("checkout", "-q", "dev")
                self.commit({"src/other.rs": "landed meanwhile"})
                self.git("merge", "-q", "--no-ff", "-m", "m", "task")
                self.green = []
                self.assertEqual(self.full("gate-check.yml", "pull_request", "refs/pull/1/merge"), full)

    def pull(self, workflow, *changes):
        """What a pull request with these changes runs: (the program checks, the scarce machines too)."""
        self.git("checkout", "-q", "-B", "dev", self.start)
        self.git("checkout", "-q", "-B", "task")
        for change in changes:
            self.commit(change)
        self.git("checkout", "-q", "dev")
        self.git("merge", "-q", "--no-ff", "-m", "m", "task")
        full, scarce, self.why = ci_scope.decide(workflow, "pull_request", "refs/pull/1/merge", root=self.root)
        return full, scarce

    def test_a_pull_request_uses_the_scarce_machines_only_for_what_they_check(self):
        gate, ide = "gate-check.yml", "ide.yml"
        for workflow, name, scarce in (
                (gate, "src/main.rs", False), (ide, "src/main.rs", False),
                (gate, "crates/kiana-sandbox/src/a.rs", True), (ide, "crates/kiana-sandbox/src/a.rs", False),
                (gate, "crates/kiana-config/src/a.rs", True), (gate, "scripts/install.sh", True),
                (gate, "ide/src/a.mjs", False), (ide, "ide/src/a.mjs", True),
                (ide, "crates/kiana-desktop-core/src/a.rs", True), (ide, "cloud/web/kiana-512.png", True),
                (gate, "Cargo.lock", True), (ide, "crates/x/Cargo.toml", True), (ide, "rust-toolchain.toml", True)):
            with self.subTest(workflow=workflow, name=name):
                self.assertEqual(self.pull(workflow, {"docs/a.md": "b", name: "changed"}), (True, scarce))
                self.assertEqual("合进 dev 后再跑" in self.why, not scarce)
        self.assertEqual(self.pull(gate, {"docs/a.md": "b"}), (False, False))

    def test_mac_code_anywhere_runs_the_mac_tests_even_when_it_is_removed(self):
        mac = '#[cfg(target_os = "macos")]\nfn f() {}\n'
        self.assertEqual(self.pull("gate-check.yml", {"crates/x/src/new.rs": mac}), (True, True))
        self.start = self.commit({"crates/x/src/old.rs": mac})
        self.assertEqual(self.pull("gate-check.yml", {"crates/x/src/old.rs": "fn f() {}"}), (True, True))
        self.assertEqual(self.pull("gate-check.yml", {"src/main.rs": "changed"}), (True, False))

    def test_dev_runs_the_scarce_machines_for_every_program_change(self):
        self.commit({"src/main.rs": "changed"})
        for workflow in ("gate-check.yml", "ide.yml"):
            self.assertEqual(ci_scope.decide(workflow, "push", "refs/heads/dev", root=self.root)[:2], (True, True))

    def test_an_error_runs_everything_and_says_so(self):
        output, summary = self.root / "output", self.root / "summary"
        with mock.patch.object(ci_scope, "decide", side_effect=OSError("offline")), \
                mock.patch.dict(os.environ, dict(GITHUB_EVENT_NAME="push", GITHUB_REF="refs/heads/dev",
                                                 GITHUB_OUTPUT=str(output), GITHUB_STEP_SUMMARY=str(summary))), \
                mock.patch("sys.argv", ["ci_scope.py", "gate-check.yml"]), contextlib.redirect_stdout(io.StringIO()):
            ci_scope.main()
        self.assertEqual(output.read_text(), "full=true\nscarce=true\n")
        self.assertIn("offline", summary.read_text(encoding="utf-8"))


class Workflows(unittest.TestCase):
    """The scripts that CI trusts to be covered by the light run must not be used in a job that it skips."""

    def jobs(self, name):
        text = (WORKFLOWS / name).read_text(encoding="utf-8").split("\njobs:\n", 1)[1]
        return {job[1]: job[2] for job in re.finditer(r"(?m)^  ([\w-]+):\n((?:(?:    .*|  #.*)?\n)*)", text)}

    def test_only_the_document_checks_are_never_skipped(self):
        for name, always in (("gate-check.yml", {"changes", "gate-contract", "gate-red"}),
                             ("cloud.yml", {"changes"}), ("ide.yml", {"changes"})):
            jobs = self.jobs(name)
            self.assertIn(f"scripts/ci_scope.py {name}\n", jobs["changes"])
            for job, body in jobs.items():
                with self.subTest(workflow=name, job=job):
                    skips = "    needs: changes\n    if: needs.changes.outputs.full == 'true'" in body
                    self.assertEqual(skips, job not in always)
                    if skips:
                        used = set(re.findall(r"scripts/[\w./-]+", body))
                        self.assertEqual([x for x in used if devloop.matches(x, ci_scope.LIGHT)], [])
        jobs = self.jobs("gate-check.yml")
        needs = re.search(r"needs: \[(.+)\]", jobs["gate-red"])[1].split(", ")
        self.assertEqual(set(needs), set(jobs) - {"gate-red"})

    def test_only_the_mac_and_installer_jobs_can_wait_for_dev(self):
        asks = "needs.changes.outputs.scarce"
        gate, ide, cloud = map(self.jobs, ("gate-check.yml", "ide.yml", "cloud.yml"))
        self.assertEqual([job for job, body in gate.items() if asks in body], ["verify-seatbelt-macos"])
        # Not knowing must run the job, so only an exact "false" may skip it.
        self.assertIn(f"    if: needs.changes.outputs.full == 'true' && {asks} != 'false'\n",
                      gate["verify-seatbelt-macos"])
        self.assertEqual([job for job, body in cloud.items() if asks in body], [])
        few, every = re.search(rf"fromJSON\({asks} == 'false' && '(.+?)' \|\| '(.+?)'\)", ide["package"], re.S).groups()
        self.assertEqual([row["target"] for row in json.loads(few)], ["linux-x86_64"])
        self.assertEqual([row["target"] for row in json.loads(every)],
                         ["linux-x86_64", "macos-aarch64", "macos-x86_64", "windows-x86_64"])
        for jobs in (gate, ide):
            self.assertIn("      scarce: ${{ steps.scope.outputs.scarce }}\n", jobs["changes"])

    def test_a_pull_request_compiles_before_any_other_job_starts(self):
        jobs = self.jobs("gate-check.yml")
        steps = jobs["changes"].split("\n      - ")
        compile_step = next(step for step in steps if "cargo check" in step)
        only = "if: github.event_name == 'pull_request' && steps.scope.outputs.full == 'true'"
        self.assertIn(only, compile_step)
        # Only code that does not compile stops the other jobs. verify reports format and clippy findings
        # next to the test results, so one round shows them all.
        self.assertEqual(re.findall(r"cargo (\w+)", compile_step.split("run:", 1)[1]), ["check"])
        for command in re.findall(r"run: (cargo check .+)", compile_step):
            self.assertIn(command, jobs["verify"])
        for command in ("cargo fmt --all --check", "cargo clippy --locked --workspace"):
            self.assertIn(command, jobs["verify"])
        self.assertEqual(steps.index(compile_step), len(steps) - 1)

    def test_platform_tests_follow_compile_even_after_clippy_failure(self):
        jobs = self.jobs("gate-check.yml")
        for job, prefix, first_test in (("check-windows", "windows", "Build kiana-env daemon"),
                                        ("verify-seatbelt-macos", "macos", "Run live Seatbelt tests")):
            steps = jobs[job].split("\n      - ")
            compile_step = next(step for step in steps if "name: Compile workspace binaries" in step)
            clippy = next(step for step in steps if "name: Run workspace clippy" in step)
            first = next(step for step in steps if "name: " + first_test in step)
            self.assertLess(steps.index(compile_step), steps.index(clippy))
            self.assertIn("-- -D warnings", clippy)
            for step in (clippy, first):
                self.assertIn(f"steps.{prefix}_compile.outcome == 'success'", step)
                self.assertIn("!cancelled()", step)
                self.assertNotIn("continue-on-error", step)
        sdk = jobs["sdk-real-binary"]
        self.assertIn("-r scripts/ssh_fixture_requirements.txt", sdk)
        self.assertIn("python3 -c 'import paramiko'", sdk)
        self.assertIn("command -v ssh-keygen", sdk)
        self.assertLess(sdk.index("Install the Linux SSH fixture dependencies"),
                        sdk.index("Build the Kiana CLI for SDK tests"))

    def test_workspace_integration_reports_after_unit_failure_without_certification(self):
        verify = self.jobs("gate-check.yml")["verify"]
        steps = verify.split("\n      - ")
        unit = next(step for step in steps if 'name: Workspace unit tests' in step)
        integration = next(step for step in steps if 'name: Workspace integration tests' in step)
        certification = next(step for step in steps if 'name: Write a CI-bound gate record' in step)
        self.assertIn("id: workspace_lib", unit)
        when = (
            "if: ${{ !cancelled() && steps.tools.outcome == 'success' && steps.compile.outcome == 'success' "
            "&& steps.test_programs.outcome == 'success' && (steps.workspace_lib.outcome == 'success' "
            "|| steps.workspace_lib.outcome == 'failure') }}"
        )
        self.assertIn(when, integration)
        self.assertEqual(len(re.findall(r"^        if:", integration, re.M)), 1)
        self.assertIn("evidence/CI/nextest-lib.xml", integration)
        self.assertNotIn("continue-on-error:", unit + integration + certification)
        self.assertNotIn("\n        if:", certification)

    def test_protocol_snapshot_diagnostics_only_follow_failed_integration(self):
        verify = self.jobs("gate-check.yml")["verify"]
        steps = verify.split("\n      - ")
        diagnostic = next(step for step in steps if 'name: Collect pending protocol snapshots' in step)
        self.assertIn("if: ${{ !cancelled() && steps.workspace.outcome == 'failure' }}", diagnostic)
        self.assertIn("INSTA_UPDATE: new", diagnostic)
        self.assertIn("for name in protocol_schema_snapshot typescript_types_snapshot;", diagnostic)
        self.assertIn('exit "$snapshot_status"', diagnostic)
        self.assertNotIn("continue-on-error:", diagnostic)

    def test_every_listed_file_exists_and_can_be_skipped(self):
        names = devloop.git("ls-files", root=devloop.ROOT).splitlines()
        for pattern in {pattern for _, patterns in ci_scope.SCARCE.values() for pattern in patterns}:
            with self.subTest(pattern=pattern):
                self.assertTrue(any(devloop.matches(name, [pattern]) for name in names))
        for pattern in ci_scope.LIGHT:
            with self.subTest(pattern=pattern):
                self.assertTrue(any(devloop.matches(name, [pattern]) for name in names))
                if "*" not in pattern:
                    self.assertEqual(ci_scope.readers(pattern), [])


if __name__ == "__main__":
    unittest.main()

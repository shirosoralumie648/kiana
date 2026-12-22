"""Decide what CI runs in a small repository with real history, and read the real workflows."""

import contextlib
import io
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

    def test_an_error_runs_everything_and_says_so(self):
        output, summary = self.root / "output", self.root / "summary"
        with mock.patch.object(ci_scope, "decide", side_effect=OSError("offline")), \
                mock.patch.dict(os.environ, dict(GITHUB_EVENT_NAME="push", GITHUB_REF="refs/heads/dev",
                                                 GITHUB_OUTPUT=str(output), GITHUB_STEP_SUMMARY=str(summary))), \
                mock.patch("sys.argv", ["ci_scope.py", "gate-check.yml"]), contextlib.redirect_stdout(io.StringIO()):
            ci_scope.main()
        self.assertEqual(output.read_text(), "full=true\n")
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
                    skips = "    needs: changes\n    if: needs.changes.outputs.full == 'true'\n" in body
                    self.assertEqual(skips, job not in always)
                    if skips:
                        used = set(re.findall(r"scripts/[\w./-]+", body))
                        self.assertEqual([x for x in used if devloop.matches(x, ci_scope.LIGHT)], [])
        jobs = self.jobs("gate-check.yml")
        needs = re.search(r"needs: \[(.+)\]", jobs["gate-red"])[1].split(", ")
        self.assertEqual(set(needs), set(jobs) - {"gate-red"})

    def test_every_listed_file_exists_and_can_be_skipped(self):
        names = devloop.git("ls-files", root=devloop.ROOT).splitlines()
        for pattern in ci_scope.LIGHT:
            with self.subTest(pattern=pattern):
                self.assertTrue(any(devloop.matches(name, [pattern]) for name in names))
                if "*" not in pattern:
                    self.assertEqual(ci_scope.readers(pattern), [])


if __name__ == "__main__":
    unittest.main()

"""Synthetic history, real Git, and a frozen compatibility replay."""
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

from git_compat_evidence import _run_bounded, git, summarize


def fixture(root):
    git(root, "init", "-q")
    git(root, "config", "user.email", "fixture@example.invalid")
    git(root, "config", "user.name", "Fixture")
    old = root / "codec.py"
    base = 'def decode(obj):\n    return obj["current"]\n'
    compatible = base.replace('obj["current"]', 'obj.get("current", obj.get("legacy"))')
    old.write_text(base)
    git(root, "add", "--", "codec.py")
    git(root, "commit", "-qm", "Add current format")
    old.write_text(compatible)
    git(root, "commit", "-qam", "Support opening existing legacy files")
    git(root, "mv", "--", "codec.py", "reader.py")
    git(root, "commit", "-qm", "Rename decoder")
    renamed = root / "reader.py"
    renamed.write_text(base)
    git(root, "commit", "-qam", "Drop legacy fallback")
    removed = git(root, "rev-parse", "HEAD").decode().strip()
    git(root, "revert", "--no-edit", removed)
    restored = git(root, "rev-parse", "HEAD").decode().strip()
    (root / "other").mkdir()
    (root / "other/reader.py").write_text("# legacy unrelated\n")
    git(root, "add", "--", "other/reader.py")
    git(root, "commit", "-qm", "Unrelated reader")
    return removed, restored


def evaluate(root, evidence):
    known = any(record.get("reverts") and "legacy" in " ".join(record["snippet"])
                for record in evidence)
    # Frozen maintenance action: replace current field name. History can flag
    # the exact backwards-compatibility assertion before choosing the rewrite.
    original = (root / "reader.py").read_text()
    proposed = (original.replace('"current"', '"replacement"') if known else
                'def decode(obj):\n    return obj["replacement"]\n')
    with tempfile.TemporaryDirectory() as folder:
        candidate = Path(folder) / "candidate.py"
        candidate.write_text(proposed)
        check = (
            "import runpy,sys;"
            "f=runpy.run_path(sys.argv[1])['decode'];"
            "assert f({'replacement':42})==42;"
            "assert f({'legacy':7})==7"
        )
        run = subprocess.run([sys.executable, "-I", "-B", "-c", check, str(candidate)],
                             capture_output=True, check=False)
    return {"missed_compat": int(not known), "passed": run.returncode == 0,
            "context_bytes": len(original.encode()) + len(json.dumps(evidence).encode())}


class GitEvidence(unittest.TestCase):
    def test_rename_revert_path_isolation_and_baseline(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder).resolve()
            removed, restored = fixture(root)
            evidence = summarize(root, "reader.py", "legacy")
            records = evidence["records"]
            self.assertEqual(len(records), 3)
            self.assertEqual((records[0]["commit"], records[0]["reverts"]), (restored, removed))
            self.assertEqual(records[1]["selected_for"], "explicit_reference")
            self.assertEqual(records[2]["renamed_from"], "codec.py")
            self.assertTrue(all(row["path"] == "reader.py" for row in records))
            for record in records:
                patch = git(root, "show", "--format=", record["commit"]).decode()
                self.assertTrue(all(line in patch.splitlines() for line in record["snippet"]))
            before = git(root, "status", "--porcelain")
            baseline, enriched = evaluate(root, []), evaluate(root, records)
            self.assertFalse(baseline["passed"])
            self.assertTrue(enriched["passed"])
            self.assertEqual(git(root, "status", "--porcelain"), before)
            print("GIT_COMPAT", json.dumps({"baseline": baseline, "with_history": enriched,
                                           "verified_records": len(records)}))

    def test_shallow_boundary_and_unrelated_basename(self):
        with tempfile.TemporaryDirectory() as source, tempfile.TemporaryDirectory() as dest:
            parent = Path(source).resolve()
            fixture(parent)
            root = Path(dest).resolve()
            git(root, "init", "-q")
            # Synthesize a shallow boundary at the source tip without network or clone.
            obj = root / ".git/objects"
            shutil.copytree(parent / ".git/objects", obj, dirs_exist_ok=True)
            head = git(parent, "rev-parse", "HEAD")
            (root / ".git/refs/heads/master").write_bytes(head)
            (root / ".git/HEAD").write_text("ref: refs/heads/master\n")
            (root / ".git/shallow").write_bytes(head)
            shutil.copy(parent / "reader.py", root / "reader.py")
            r = summarize(root, "reader.py", "legacy")
            self.assertTrue(r["shallow"])
            self.assertFalse(r["history_complete"])
            self.assertNotIn("reverts", json.dumps(r["records"]))
            self.assertTrue(r["current_requirement"].startswith("unknown"))

    def test_space_containing_worktree_round_trip(self):
        with tempfile.TemporaryDirectory(prefix="kiana evidence ") as folder:
            root = Path(folder).resolve()
            self.assertIn(" ", str(root))
            removed, restored = fixture(root)
            evidence = summarize(root, "reader.py", "legacy")
            records = evidence["records"]
            self.assertEqual(len(records), 3)
            self.assertEqual((records[0]["commit"], records[0]["reverts"]), (restored, removed))
            baseline, enriched = evaluate(root, []), evaluate(root, records)
            self.assertFalse(baseline["passed"])
            self.assertTrue(enriched["passed"])


class BoundedRead(unittest.TestCase):
    @staticmethod
    def emit(count):
        return [sys.executable, "-c", f"import sys; sys.stdout.write('x' * {count})"]

    def test_exact_byte_budget_is_returned(self):
        data = _run_bounded(self.emit(4096), None, limit=4096)
        self.assertEqual(data, b"x" * 4096)

    def test_one_byte_over_budget_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "byte budget"):
            _run_bounded(self.emit(4097), None, limit=4096)

    def test_timeout_terminates_and_reaps_process(self):
        original = subprocess.Popen
        created = []

        def recording(*args, **kwargs):
            proc = original(*args, **kwargs)
            created.append(proc)
            return proc

        subprocess.Popen = recording
        try:
            with self.assertRaisesRegex(TimeoutError, "time budget"):
                _run_bounded([sys.executable, "-c", "import time; time.sleep(3)"],
                             None, timeout=0.2)
        finally:
            subprocess.Popen = original
        self.assertEqual(len(created), 1)
        self.assertIsNotNone(created[0].poll())

    def test_abnormal_exit_is_reported_without_partial_output(self):
        command = [sys.executable, "-c",
                   "import sys; sys.stdout.write('partial'); sys.exit(3)"]
        with self.assertRaisesRegex(ValueError, "could not be verified"):
            _run_bounded(command, None)

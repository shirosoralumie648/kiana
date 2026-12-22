"""Synthetic history, real Git, and a frozen compatibility replay."""
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

from git_compat_evidence import git, summarize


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
        run = subprocess.run(["python3", "-I", "-B", "-c", check, str(candidate)],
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

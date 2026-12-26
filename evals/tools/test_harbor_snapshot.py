"""Local fingerprints must change only when a selected evaluation input changes."""

import hashlib
import os
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
from harbor_snapshot import snapshot_inputs


class HarborSnapshotTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name)
        self.task = self.root / "selected"
        self.task.mkdir()
        self.runner = self.task / "run.sh"
        self.runner.write_text("exit 0\n")
        self.adapter = self.root / "adapter"
        self.adapter.mkdir()
        for name in ("kiana_agent.py", "kiana_atif.py", "host-gateway.yaml"):
            (self.adapter / name).write_text(name)
        self.binary = self.root / "kiana-test"

    def snapshot(self):
        return snapshot_inputs(self.root, ["selected"], self.adapter, self.binary)

    def test_only_selected_task_content_names_and_modes_are_bound(self):
        original = self.snapshot()
        (self.root / "unrelated").write_text("changes")
        os.utime(self.runner, (123456, 123456))
        self.assertEqual(self.snapshot(), original)
        self.runner.write_text("exit 1\n")
        self.assertNotEqual(self.snapshot(), original)
        self.runner.write_text("exit 0\n")
        self.runner.chmod(self.runner.stat().st_mode ^ 0o100)
        self.assertNotEqual(self.snapshot(), original)
        self.runner.chmod(self.runner.stat().st_mode ^ 0o100)
        self.assertEqual(self.snapshot(), original)
        self.runner.rename(self.task / "run-new.sh")
        self.assertNotEqual(self.snapshot(), original)

    def test_adapter_binary_and_linked_inputs(self):
        original = self.snapshot()
        self.assertIsNone(original["kiana_binary_sha256"])
        self.binary.write_bytes(b"binary")
        self.assertEqual(self.snapshot()["kiana_binary_sha256"], hashlib.sha256(b"binary").hexdigest())
        self.binary.unlink()
        compose = self.adapter / "host-gateway.yaml"
        compose.write_text("changed compose")
        self.assertNotEqual(self.snapshot()["adapter_sha256"], original["adapter_sha256"])
        external = self.root / "external"
        external.write_text("first")
        (self.task / "fixture").symlink_to(external)
        before = self.snapshot()["task_tree_sha256"]
        external.write_text("second")
        self.assertNotEqual(self.snapshot()["task_tree_sha256"], before)
        (self.task / "cycle").symlink_to(self.task)
        with self.assertRaisesRegex(ValueError, "cycle"):
            self.snapshot()

    def test_invalid_task_is_rejected(self):
        for task in ("", "..", "does-not-exist", "/outside"):
            with self.subTest(task=task), self.assertRaises(ValueError):
                snapshot_inputs(self.root, [task], self.adapter, None)


if __name__ == "__main__":
    unittest.main()

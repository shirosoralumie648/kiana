import shutil
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stderr
from io import StringIO
from pathlib import Path
from unittest.mock import patch

import check_terminal_leaks as guard


@unittest.skipUnless(sys.platform.startswith("linux"), "needs Linux /proc")
class TerminalLeaks(unittest.TestCase):
    def test_only_owned_working_directory_matches_even_after_cwd_is_deleted(self):
        with tempfile.TemporaryDirectory() as root:
            root = Path(root)
            executable = root / "kiana"
            shutil.copy2("/bin/cat", executable)
            marker = root / "marked"
            working = marker / "project"
            working.mkdir(parents=True)
            outside = root / "outside"
            outside.mkdir()

            with (
                subprocess.Popen([executable], cwd=working, stdin=subprocess.PIPE) as scoped,
                subprocess.Popen([executable], cwd=outside, stdin=subprocess.PIPE) as other,
            ):
                try:
                    self.assertEqual(guard.kiana_processes(marker.resolve()), [scoped.pid])
                    working.rmdir()
                    self.assertEqual(guard.kiana_processes(marker.resolve()), [scoped.pid])
                    self.assertIsNone(other.poll())
                finally:
                    scoped.stdin.close()
                    other.stdin.close()

    def test_report_preserves_test_failure_and_retains_the_marker_when_leaking(self):
        with tempfile.TemporaryDirectory() as directory:
            marker = Path(directory)
            diagnostics = StringIO()
            with (
                redirect_stderr(diagnostics),
                patch.object(guard, "kiana_processes", return_value=[123]),
                patch.object(guard.time, "monotonic", side_effect=[0, 5, 5, 10]),
            ):
                self.assertEqual(guard.report_after_exit(marker, 0), 1)
                self.assertEqual(guard.report_after_exit(marker, 7), 7)
            self.assertTrue(marker.is_dir())
            self.assertIn("PID 123", diagnostics.getvalue())

    def test_main_scopes_the_child_and_preserves_its_exit_status(self):
        program = (
            "import os; "
            "assert os.environ['TMPDIR'].startswith('/tmp/kt-'); "
            "raise SystemExit(7)"
        )
        self.assertEqual(guard.main([sys.executable, "-c", program]), 7)

import os
import sys
from dataclasses import replace
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

SDK_ROOT = Path(__file__).resolve().parents[1]
if str(SDK_ROOT) not in sys.path:
    sys.path.insert(0, str(SDK_ROOT))

from kiana_sdk import (  # noqa: E402
    InitializeRequest, KianaClient, KianaOptions, KianaSdkError, ToolCallOutput, ToolDefinition,
)


@unittest.skipUnless(os.environ.get("KIANA_BIN"), "set KIANA_BIN to the compiled Kiana executable")
class RealBinaryTest(unittest.TestCase):
    def test_initialize_session_and_lifecycle(self):
        executable = str(Path(os.environ["KIANA_BIN"]).resolve())
        with TemporaryDirectory(prefix="kiana-sdk-py-") as directory:
            root = Path(directory)
            tool = ToolDefinition("sdk_status", "Read host status", {"type": "object"})
            options = KianaOptions(
                executable=executable,
                cwd=directory,
                env={"HOME": directory, "KIANA_CODING_AGENT_DIR": str(root / "agent")},
                offline=True,
                no_extensions=True,
                no_mcp=True,
                session_dir=str(root / "sessions"),
                initialize=InitializeRequest(
                    max_line_bytes=65536,
                    host_tools=[tool],
                ),
                tool_handlers={"sdk_status": lambda request, cancel: ToolCallOutput(content="ready")},
                startup_timeout=15,
            )
            with KianaClient.connect(options) as session:
                response = session.initialize_response
                self.assertIsNotNone(response)
                self.assertEqual(response.protocol_version, "1.0")
                self.assertEqual(response.max_line_bytes, 65536)
                self.assertTrue(response.capabilities["multimodal_input"])
                self.assertTrue(session.session_id)
                session.interrupt()
            duplicated = replace(options, initialize=InitializeRequest(host_tools=[tool, tool]))
            with self.assertRaisesRegex(KianaSdkError, "sdk_status.*already registered"):
                with KianaClient.connect(duplicated):
                    self.fail("Kiana accepted a duplicate host tool declaration")

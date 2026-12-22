"""Exercise the WP15 command map and live adapter checks."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import check_work_command_map as command_map


class CommandMapTests(unittest.TestCase):
    def test_evidence_row_rejects_unregistered_aliases(self):
        manifest = json.loads((command_map.ROOT / "protocol/manifest.json").read_text(encoding="utf-8"))
        previews = '预览 `evidence.preview` 或 `detail.read{kind:"evidence"}`'
        invalid_mappings = {
            "evidence.list": '`evidence.list` / `evidence.get`；预览 `detail.read{kind:"evidence"}`',
            "evidence.get": '`evidence.get` 或 `detail.read{kind:"evidence"}`',
        }
        self.assertIn(previews, command_map.CANONICAL_TABLE)
        for alias, mapping in invalid_mappings.items():
            with self.subTest(alias=alias):
                plan = command_map.CANONICAL_TABLE.replace(previews, mapping)
                with self.assertRaises(ValueError) as failure:
                    command_map.verify(plan, manifest)
                self.assertEqual(str(failure.exception), f"evidence: unknown v3 wire name '{alias}'")


class LiveAdapterGateTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)

    def write_adapter(self, path, source):
        path = self.root / command_map.CONTROL_PATH / path
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(source, encoding="utf-8")

    def run_gate(self):
        return subprocess.run(
            [
                sys.executable, str(Path(command_map.__file__)), "--root", str(self.root),
                "--manifest", str(command_map.ROOT / "protocol/manifest.json"),
            ],
            capture_output=True,
            check=False,
            encoding="utf-8",
        )

    def test_reports_real_fallbacks_in_split_and_nested_adapters(self):
        self.write_adapter("live_adapter.rs", "fn active() { Ok(()) }\n")
        fixtures = {
            "live_adapter_commands.rs": "return Err(ErrorCode::FeatureDeferred);",
            "nested/live_adapter_parts.rs": "projection.ok_or(ErrorCode /* detail */ ::\n FeatureDeferred)?;",
            "live_adapter/approval.rs": "Err(ProtocolError::new(ErrorCode::FeatureDeferred))",
        }
        for path, statement in fixtures.items():
            self.write_adapter(path, f"fn unavailable() {{\n    {statement}\n}}\n")

        result = self.run_gate()

        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        for path in fixtures:
            self.assertIn(f"{command_map.CONTROL_PATH}/{path}:2:", result.stderr)
        self.assertNotIn("live_adapter.rs:", result.stderr)

    def test_ignores_comment_and_literal_examples(self):
        self.write_adapter(
            "live_adapter.rs",
            '// Previously returned ErrorCode::FeatureDeferred\n'
            '/* An outer /* ErrorCode::FeatureDeferred */ comment */\n'
            'const OLD: &str = "ErrorCode::FeatureDeferred";\n'
            'const RAW: &str = r#"ErrorCode::FeatureDeferred"#;\n',
        )
        self.write_adapter("dispatcher.rs", "fn deferred() { Err(ErrorCode::FeatureDeferred) }\n")

        result = self.run_gate()

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("1 live adapter source files checked", result.stdout)

    def test_rejects_grouped_variant_import_and_qualified_use_of_aliased_enum(self):
        self.write_adapter(
            "live_adapter.rs",
            "use protocol::ErrorCode::{Busy, FeatureDeferred as Deferred};\n"
            "fn fallback() { Err(Deferred) }\n",
        )
        self.write_adapter(
            "live_adapter_commands.rs",
            "use protocol::ErrorCode as Code;\n"
            "fn fallback() { Err(Code::FeatureDeferred) }\n",
        )

        result = self.run_gate()

        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("live_adapter.rs:1:", result.stderr)
        self.assertIn("live_adapter_commands.rs:2:", result.stderr)

    def test_missing_live_adapter_fails_when_the_control_directory_exists(self):
        self.write_adapter("dispatcher.rs", "fn dispatch() {}\n")

        result = self.run_gate()

        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("no live adapter Rust sources found", result.stderr)

"""Exercise scripts/symbolize_crash.py with fixture archives and a fake symbolizer."""

from __future__ import annotations

import contextlib
import io
import json
import os
from pathlib import Path
import struct
import sys
import tarfile
import tempfile
import unittest
from unittest import mock
import zipfile

import symbolize_crash


FAKE_SYMBOLIZER = '''#!{python}
import json
import os
import sys

args = sys.argv[1:]
log = os.environ.get("FAKE_SYMBOLIZER_LOG")
if log:
    with open(log, "a", encoding="utf-8") as handle:
        handle.write(" ".join(args) + "\\n")
if os.environ.get("FAKE_SYMBOLIZER_MODE") == "unresolved":
    print("??")
    print("??:0:0")
else:
    print(json.dumps({{"Address": args[-1], "Symbol": [{{
        "FunctionName": "kiana::main",
        "FileName": "crates/kiana-coding-agent/src/main.rs",
        "Line": 42,
        "Column": 1,
    }}]}}))
'''


def macho_with_text_vmaddr(vmaddr: int) -> bytes:
    header = struct.pack("<IiiIIIII", 0xFEEDFACF, 0x0100000C, 0, 2, 1, 72, 0, 0)
    segment = struct.pack(
        "<II16sQQQQiiII", 0x19, 72, b"__TEXT".ljust(16, b"\0"),
        vmaddr, 0x4000, 0, 0x4000, 5, 5, 0, 0,
    )
    return header + segment


class SymbolizeCrashTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.bindir = self.root / "bin"
        self.bindir.mkdir()
        self.fake = self.bindir / "llvm-symbolizer"
        self.fake.write_text(FAKE_SYMBOLIZER.format(python=sys.executable), encoding="utf-8")
        self.fake.chmod(0o755)
        self.log = self.root / "symbolizer.log"
        env = mock.patch.dict(os.environ, {
            "PATH": str(self.bindir) + os.pathsep + os.environ.get("PATH", ""),
            "FAKE_SYMBOLIZER_LOG": str(self.log),
        })
        env.start()
        self.addCleanup(env.stop)

    def make_tar(self, name: str, members: dict[str, bytes], symlink: str | None = None) -> Path:
        path = self.root / name
        with tarfile.open(path, "w:gz") as archive:
            for member_name, data in members.items():
                info = tarfile.TarInfo(member_name)
                info.size = len(data)
                archive.addfile(info, io.BytesIO(data))
            if symlink is not None:
                info = tarfile.TarInfo(symlink)
                info.type = tarfile.SYMTYPE
                info.linkname = "kiana.dwp"
                archive.addfile(info)
        return path

    def make_zip(self, name: str, members: dict[str, bytes]) -> Path:
        path = self.root / name
        with zipfile.ZipFile(path, "w") as archive:
            for member_name, data in members.items():
                archive.writestr(member_name, data)
        return path

    def linux_archive(self, build_id: str = "v0.1.0-abc-linux-x86_64") -> Path:
        return self.make_tar("kiana-v0.1.0-linux-x86_64.symbols.tar.gz", {
            "BUILD-ID": (build_id + "\n").encode(),
            "platform": b"linux-x86_64\n",
            "kiana.dwp": b"debug",
        })

    def write_event(self, payload: object, name: str = "crash.json") -> Path:
        path = self.root / name
        path.write_text(json.dumps(payload), encoding="utf-8")
        return path

    def invoke(self, argv: list[str]) -> tuple[int, str, str]:
        stdout, stderr = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
            code = symbolize_crash.main(argv)
        return code, stdout.getvalue(), stderr.getvalue()

    def test_linux_archive_symbolizes_relative_offsets(self):
        archive = self.linux_archive()
        crash = self.write_event({
            "event": "crash",
            "stack": ["0000000000001234", "00000000000000ff"],
            "buildId": "v0.1.0-abc-linux-x86_64",
        })
        code, out, err = self.invoke(["--symbols", str(archive), "--crash", str(crash)])
        self.assertEqual(code, 0, err)
        lines = out.splitlines()
        self.assertEqual(len(lines), 2)
        self.assertIn("#0 0x0000000000001234 kiana::main at crates/kiana-coding-agent/src/main.rs:42", lines[0])
        self.assertIn("#1 0x00000000000000ff", lines[1])
        self.assertNotIn(str(self.root), out)
        calls = self.log.read_text(encoding="utf-8").splitlines()
        self.assertEqual(len(calls), 2)
        # backtrace 的返回地址要减 1 才落在调用指令上。
        self.assertIn("0x0000000000001233", calls[0])
        self.assertNotIn("0x0000000000001234", calls[0])
        self.assertIn("--demangle", calls[0])
        self.assertIn("--inlines", calls[0])

    def test_windows_zip_archive_symbolizes_rva(self):
        archive = self.make_zip("kiana-v0.1.0-windows-x86_64.symbols.zip", {
            "BUILD-ID": b"v0.1.0-abc-windows-x86_64\n",
            "platform": b"windows-x86_64\n",
            "kiana.pdb": b"pdb",
        })
        crash = self.write_event({
            "event": "crash", "stack": ["0000000000002a00"],
            "buildId": "v0.1.0-abc-windows-x86_64",
        })
        code, out, err = self.invoke(["--symbols", str(archive), "--crash", str(crash)])
        self.assertEqual(code, 0, err)
        self.assertIn("#0 0x0000000000002a00 kiana::main at crates/kiana-coding-agent/src/main.rs:42", out)

    def test_macos_archive_adds_text_vmaddr(self):
        archive = self.make_tar("kiana-v0.1.0-macos-aarch64.symbols.tar.gz", {
            "BUILD-ID": b"v0.1.0-abc-macos-aarch64\n",
            "platform": b"macos-aarch64\n",
            "kiana.dSYM/Contents/Resources/DWARF/kiana": macho_with_text_vmaddr(0x100000000),
        })
        crash = self.write_event({
            "event": "crash", "stack": ["0000000000001234"],
            "buildId": "v0.1.0-abc-macos-aarch64",
        })
        code, out, err = self.invoke(["--symbols", str(archive), "--crash", str(crash)])
        self.assertEqual(code, 0, err)
        self.assertIn("kiana::main", out)
        self.assertIn("0x0000000100001233", self.log.read_text(encoding="utf-8"))

    def test_build_id_mismatch_reports_both_values(self):
        archive = self.linux_archive(build_id="v0.1.0-aaa-linux-x86_64")
        crash = self.write_event({
            "event": "crash", "stack": ["0000000000001234"],
            "buildId": "v0.1.0-bbb-linux-x86_64",
        })
        code, _, err = self.invoke(["--symbols", str(archive), "--crash", str(crash)])
        self.assertEqual(code, 2)
        self.assertIn("v0.1.0-aaa-linux-x86_64", err)
        self.assertIn("v0.1.0-bbb-linux-x86_64", err)

    def test_missing_build_id_and_debug_file_are_rejected(self):
        crash = self.write_event({
            "event": "crash", "stack": ["0000000000001234"],
            "buildId": "v0.1.0-abc-linux-x86_64",
        })
        archive = self.make_tar("no-build-id.tar.gz", {
            "platform": b"linux-x86_64\n", "kiana.dwp": b"debug",
        })
        code, _, err = self.invoke(["--symbols", str(archive), "--crash", str(crash)])
        self.assertEqual(code, 2)
        self.assertIn("BUILD-ID", err)
        archive = self.make_tar("no-debug.tar.gz", {
            "BUILD-ID": b"v0.1.0-abc-linux-x86_64\n", "platform": b"linux-x86_64\n",
        })
        code, _, err = self.invoke(["--symbols", str(archive), "--crash", str(crash)])
        self.assertEqual(code, 2)
        self.assertIn("调试文件", err)

    def test_old_format_event_without_build_id_is_rejected(self):
        archive = self.linux_archive()
        crash = self.write_event({"event": "crash", "stack": ["afafafafafafafaf"]})
        code, _, err = self.invoke(["--symbols", str(archive), "--crash", str(crash)])
        self.assertEqual(code, 2)
        self.assertIn("旧格式", err)
        self.assertIn("buildId", err)

    def test_rejects_unsafe_archive_members(self):
        members = {
            "BUILD-ID": b"v0.1.0-abc-linux-x86_64\n",
            "platform": b"linux-x86_64\n",
            "kiana.dwp": b"debug",
        }
        crash = self.write_event({
            "event": "crash", "stack": ["0000000000001234"],
            "buildId": "v0.1.0-abc-linux-x86_64",
        })
        cases = [
            ("../evil", None),
            ("/tmp/evil", None),
            ("kiana.dwp", "link"),
        ]
        for index, (bad, link) in enumerate(cases):
            with self.subTest(bad=bad):
                archive_members = dict(members)
                if bad != "kiana.dwp":
                    archive_members[bad] = b"evil"
                archive = self.make_tar(f"unsafe-{index}.tar.gz", archive_members, symlink=link)
                code, _, err = self.invoke(["--symbols", str(archive), "--crash", str(crash)])
                self.assertEqual(code, 2)
                self.assertTrue("unsafe" in err or "成员" in err, err)
        archive = self.make_zip("unsafe.zip", {**members, "../evil": b"evil"})
        code, _, err = self.invoke(["--symbols", str(archive), "--crash", str(crash)])
        self.assertEqual(code, 2)
        self.assertIn("unsafe", err)

    def test_queue_json_selects_crash_events_and_index(self):
        archive = self.linux_archive()
        queue = [
            {"event": "command", "command": "other", "count": 1},
            {"event": "crash", "stack": ["0000000000001111"], "buildId": "v0.1.0-abc-linux-x86_64"},
            {"event": "crash", "stack": ["0000000000002222"], "buildId": "v0.1.0-abc-linux-x86_64"},
        ]
        crash = self.write_event(queue)
        code, out, err = self.invoke(["--symbols", str(archive), "--crash", str(crash)])
        self.assertEqual(code, 0, err)
        self.assertIn("0x0000000000001111", out)
        self.assertNotIn("0x0000000000002222", out)
        code, out, err = self.invoke([
            "--symbols", str(archive), "--crash", str(crash), "--index", "1",
        ])
        self.assertEqual(code, 0, err)
        self.assertIn("0x0000000000002222", out)
        code, _, err = self.invoke([
            "--symbols", str(archive), "--crash", str(crash), "--index", "2",
        ])
        self.assertEqual(code, 2)
        self.assertIn("超出范围", err)

    def test_wrapped_events_and_stdin(self):
        archive = self.linux_archive()
        payload = {"events": [
            {"event": "crash", "stack": ["0000000000003333"], "buildId": "v0.1.0-abc-linux-x86_64"},
        ]}
        with mock.patch("sys.stdin", io.StringIO(json.dumps(payload))):
            code, out, err = self.invoke(["--symbols", str(archive), "--crash", "-"])
        self.assertEqual(code, 0, err)
        self.assertIn("0x0000000000003333", out)

    def test_unresolved_frame_exits_one(self):
        archive = self.linux_archive()
        crash = self.write_event({
            "event": "crash", "stack": ["0000000000001234"],
            "buildId": "v0.1.0-abc-linux-x86_64",
        })
        with mock.patch.dict(os.environ, {"FAKE_SYMBOLIZER_MODE": "unresolved"}):
            code, out, _ = self.invoke(["--symbols", str(archive), "--crash", str(crash)])
        self.assertEqual(code, 1)
        self.assertIn("未还原", out)

    def test_symbolizer_override(self):
        archive = self.linux_archive()
        crash = self.write_event({
            "event": "crash", "stack": ["0000000000001234"],
            "buildId": "v0.1.0-abc-linux-x86_64",
        })
        other = self.root / "my-symbolizer"
        other.write_text(self.fake.read_text(encoding="utf-8"), encoding="utf-8")
        other.chmod(0o755)
        self.fake.unlink()
        code, out, err = self.invoke([
            "--symbols", str(archive), "--crash", str(crash), "--symbolizer", str(other),
        ])
        self.assertEqual(code, 0, err)
        self.assertIn("kiana::main", out)

    def test_missing_or_non_utf8_crash_file_is_a_clean_error(self):
        archive = self.linux_archive()
        missing = self.root / "nope.json"
        code, _, err = self.invoke(["--symbols", str(archive), "--crash", str(missing)])
        self.assertEqual(code, 2)
        self.assertIn("symbolize_crash:", err)
        self.assertNotIn("Traceback", err)
        bad = self.root / "bad.json"
        bad.write_bytes(b"\xff\xfe")
        code, _, err = self.invoke(["--symbols", str(archive), "--crash", str(bad)])
        self.assertEqual(code, 2)
        self.assertIn("symbolize_crash:", err)

    def test_macos_archive_without_dwarf_is_rejected(self):
        archive = self.make_tar("kiana-v0.1.0-macos-aarch64.symbols.tar.gz", {
            "BUILD-ID": b"v0.1.0-abc-macos-aarch64\n",
            "platform": b"macos-aarch64\n",
            "kiana.dSYM/Contents/Info.plist": b"plist",
        })
        crash = self.write_event({
            "event": "crash", "stack": ["0000000000001234"],
            "buildId": "v0.1.0-abc-macos-aarch64",
        })
        code, _, err = self.invoke(["--symbols", str(archive), "--crash", str(crash)])
        self.assertEqual(code, 2)
        self.assertIn("DWARF", err)

    def test_truncated_macho_is_a_clean_error(self):
        archive = self.make_tar("kiana-v0.1.0-macos-aarch64.symbols.tar.gz", {
            "BUILD-ID": b"v0.1.0-abc-macos-aarch64\n",
            "platform": b"macos-aarch64\n",
            "kiana.dSYM/Contents/Resources/DWARF/kiana": macho_with_text_vmaddr(0x100000000)[:48],
        })
        crash = self.write_event({
            "event": "crash", "stack": ["0000000000001234"],
            "buildId": "v0.1.0-abc-macos-aarch64",
        })
        code, _, err = self.invoke(["--symbols", str(archive), "--crash", str(crash)])
        self.assertEqual(code, 2)
        self.assertIn("symbolize_crash:", err)
        self.assertIn("Mach-O", err)
        self.assertNotIn("Traceback", err)

    def test_linux_non_pie_executable_is_rejected(self):
        def elf_header(e_type: int) -> bytes:
            return b"\x7fELF" + bytes([2, 1, 1, 0]) + b"\0" * 8 + struct.pack("<H", e_type)

        crash = self.write_event({
            "event": "crash", "stack": ["0000000000001234"],
            "buildId": "v0.1.0-abc-linux-x86_64",
        })
        for e_type, expected in ((2, 2), (3, 0)):
            with self.subTest(e_type=e_type):
                archive = self.make_tar("kiana-v0.1.0-linux-x86_64.symbols.tar.gz", {
                    "BUILD-ID": b"v0.1.0-abc-linux-x86_64\n",
                    "platform": b"linux-x86_64\n",
                    "kiana.dwp": elf_header(e_type),
                })
                code, _, err = self.invoke(["--symbols", str(archive), "--crash", str(crash)])
                self.assertEqual(code, expected, err)
                if e_type == 2:
                    self.assertIn("非 PIE", err)

    def test_metadata_whitespace_is_strict(self):
        crash = self.write_event({
            "event": "crash", "stack": ["0000000000001234"],
            "buildId": "v0.1.0-abc-linux-x86_64",
        })
        for build_id in (b"v0.1.0-abc-linux-x86_64\n\n", b" v0.1.0-abc-linux-x86_64\n"):
            with self.subTest(build_id=build_id):
                archive = self.make_tar("kiana-v0.1.0-linux-x86_64.symbols.tar.gz", {
                    "BUILD-ID": build_id,
                    "platform": b"linux-x86_64\n",
                    "kiana.dwp": b"debug",
                })
                code, _, err = self.invoke(["--symbols", str(archive), "--crash", str(crash)])
                self.assertEqual(code, 2)
                self.assertIn("BUILD-ID", err)

    def test_corrupt_archive_is_a_clean_error(self):
        archive = self.root / "broken.tar.gz"
        archive.write_bytes(b"\x1f\x8b\x08\x00not a gzip stream")
        crash = self.write_event({
            "event": "crash", "stack": ["0000000000001234"],
            "buildId": "v0.1.0-abc-linux-x86_64",
        })
        code, _, err = self.invoke(["--symbols", str(archive), "--crash", str(crash)])
        self.assertEqual(code, 2)
        self.assertIn("symbolize_crash:", err)
        self.assertNotIn("Traceback", err)


if __name__ == "__main__":
    unittest.main()

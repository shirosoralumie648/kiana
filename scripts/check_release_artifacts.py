#!/usr/bin/env python3
"""Validate release assets and scan their payloads before distribution."""

from __future__ import annotations

import argparse
import hashlib
from io import BytesIO
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import stat
import struct
import subprocess
import sys
import tarfile
import tempfile
from typing import BinaryIO
import zipfile


TAG = re.compile(
    r"v?(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)"
    r"(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?"
)
SUM_LINE = re.compile(r"([0-9a-fA-F]{64})[ \t]+\*?([A-Za-z0-9._+-]+)")
ASSET_NAME = re.compile(r"[A-Za-z0-9][A-Za-z0-9._+-]*")
PLATFORMS = (
    ("linux-x86_64.tar.gz", "linux-x64.tar.gz"),
    ("macos-aarch64.tar.gz", "darwin-arm64.tar.gz"),
    ("macos-x86_64.tar.gz", "darwin-x64.tar.gz"),
    ("windows-x86_64.zip", "windows-x64.zip"),
)
OPTIONAL_PLATFORMS = (("linux-aarch64.tar.gz", "linux-arm64.tar.gz"),)
INSTALLERS = {
    "linux-x86_64.AppImage": "x86_64-unknown-linux-gnu",
    "linux-x86_64.deb": "x86_64-unknown-linux-gnu",
    "macos-aarch64.dmg": "aarch64-apple-darwin",
    "macos-x86_64.dmg": "x86_64-apple-darwin",
    "windows-x86_64.msi": "x86_64-pc-windows-msvc",
}
SBOMS = (
    "sbom-rust.cdx.json",
    "sbom-desktop-rust.cdx.json",
    "sbom-desktop-ui.cdx.json",
    "sbom-sdk-typescript.cdx.json",
)
RELEASE_METADATA = {"CHANGELOG.md", "LICENSE", "NOTICE"}
CHECKSUM_EXCLUSIONS = {"SHA256SUMS", "manifest.json", "manifest.json.sig"}
TAR_SUFFIXES = (".tar", ".tar.gz", ".tar.bz2", ".tar.xz", ".tgz", ".tbz2", ".txz")
BLOCK_SIZE = 1024 * 1024
FORBIDDEN_TEXT = ("opencode.ai", "@opencode/", "sentry.io")
FORBIDDEN_BYTES = {
    marker.encode(encoding): marker
    for marker in FORBIDDEN_TEXT
    for encoding in ("ascii", "utf-16-le", "utf-16-be")
}
MARKER_OVERLAP = max(map(len, FORBIDDEN_BYTES)) - 1


def unique_object(pairs):
    obj = {}
    for key, value in pairs:
        if key in obj:
            raise ValueError(f"duplicate JSON key: {key}")
        obj[key] = value
    return obj


def read_json(path: Path):
    return json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=unique_object)


def read_checksums(path: Path) -> dict[str, str]:
    checksums = {}
    for line_number, line in enumerate(path.read_text(encoding="ascii").splitlines(), 1):
        match = SUM_LINE.fullmatch(line)
        if match is None:
            raise ValueError(f"malformed SHA256SUMS line {line_number}")
        digest, name = match.groups()
        if name in checksums:
            raise ValueError(f"duplicate checksum for {name}")
        checksums[name] = digest.lower()
    return checksums


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as file:
        for block in iter(lambda: file.read(BLOCK_SIZE), b""):
            digest.update(block)
    return digest.hexdigest()


def scan_path_text(path: str, display: str) -> None:
    parts = path.replace("\\", "/").casefold().split("/")
    if "reference_project" in parts:
        raise ValueError(f"{display}: forbidden reference_project path")
    for marker in FORBIDDEN_TEXT:
        if marker in path.casefold():
            raise ValueError(f"{display}: forbidden marker {marker}")


def member_name(raw_name: str, display: str) -> str:
    scan_path_text(raw_name, display)
    name = PurePosixPath(raw_name)
    if (
        name.is_absolute()
        or ".." in name.parts
        or "\\" in raw_name
        or any(ord(char) < 32 or ord(char) == 127 for char in raw_name)
        or re.match(r"^[A-Za-z]:", raw_name)
    ):
        raise ValueError(f"{display}: unsafe member path {raw_name!r}")
    return name.as_posix()


def scan_bytes(
    file: BinaryIO, display: str, *, limit: int | None = None, notice: bool = False
) -> bool:
    # A NOTICE attribution is the only content exception. Read the member
    # anyway so archive integrity checks still reach the end of its stream.
    tail = b""
    nonblank = False
    while limit != 0:
        block = file.read(BLOCK_SIZE if limit is None else min(limit, BLOCK_SIZE))
        if not block:
            break
        nonblank = nonblank or bool(block.strip())
        if not notice:
            chunk = tail + block.lower()
            for needle, marker in FORBIDDEN_BYTES.items():
                if needle in chunk:
                    raise ValueError(f"{display}: forbidden marker {marker}")
            tail = chunk[-MARKER_OVERLAP:]
        if limit is not None:
            limit -= len(block)
    return nonblank


def scan_member(
    file: BinaryIO,
    name: str,
    display: str,
    depth: int = 0,
    *,
    release_text: bool = False,
    notice: bool = False,
) -> None:
    lowered = name.lower()
    if not lowered.endswith((".zip", *TAR_SUFFIXES)):
        nonblank = scan_bytes(file, display, notice=notice)
        if release_text and not nonblank:
            raise ValueError(f"{display}: empty release metadata")
        return
    if depth >= 8:
        raise ValueError(f"{display}: archive nesting exceeds eight levels")
    # Nested streams from a tar or ZIP may be non-seekable.
    with tempfile.TemporaryFile() as nested:
        shutil.copyfileobj(file, nested, BLOCK_SIZE)
        nested.seek(0)
        inspect_archive(nested, lowered, display, depth + 1)


def inspect_archive(
    file: BinaryIO,
    name: str,
    display: str,
    depth: int = 0,
    *,
    preserve_links: bool = False,
    text_paths: frozenset[str] = frozenset(),
    allow_notice_member: bool = False,
) -> dict[str, tuple[int, int]]:
    """Return sizes and modes of regular members after checking every entry."""
    regular = {}
    seen: set[str] = set()

    def check_name(raw_name: str) -> str:
        normalized = member_name(raw_name, f"{display}:{raw_name}")
        # Portable release archives can be unpacked on a case-insensitive disk.
        key = normalized if preserve_links else normalized.casefold()
        if key in seen:
            raise ValueError(f"{display}: duplicate archive member {raw_name!r}")
        seen.add(key)
        return normalized

    def check_member(member: BinaryIO, normalized: str, location: str) -> None:
        release_text = normalized in text_paths
        is_notice = (
            (release_text or allow_notice_member)
            and PurePosixPath(normalized).name == "NOTICE"
        )
        scan_member(
            member, normalized, location, depth,
            release_text=release_text or is_notice,
            notice=is_notice,
        )

    if name.endswith(".zip"):
        with zipfile.ZipFile(file) as archive:
            scan_bytes_from_metadata(archive.comment, display)
            for entry in archive.infolist():
                normalized = check_name(entry.orig_filename)
                location = f"{display}:{normalized}"
                scan_bytes_from_metadata(entry.comment, location)
                mode = entry.external_attr >> 16
                if stat.S_IFMT(mode) not in (0, stat.S_IFDIR if entry.is_dir() else stat.S_IFREG):
                    raise ValueError(f"{location}: unsupported ZIP member type")
                if not entry.is_dir():
                    with archive.open(entry) as member:
                        check_member(member, normalized, location)
                    regular[normalized] = (entry.file_size, mode)
    else:
        mode = "r:gz" if name.endswith((".tar.gz", ".tgz")) else "r:*"
        with tarfile.open(fileobj=file, mode=mode) as archive:
            for entry in archive:
                normalized = check_name(entry.name)
                location = f"{display}:{normalized}"
                for value in entry.pax_headers.values():
                    scan_path_text(value, location)
                if entry.isfile():
                    member = archive.extractfile(entry)
                    if member is None:
                        raise ValueError(f"{location}: cannot read archive member")
                    with member:
                        check_member(member, normalized, location)
                    regular[normalized] = (entry.size, entry.mode)
                elif preserve_links and (entry.issym() or entry.islnk()):
                    scan_path_text(entry.linkname, location)
                elif not entry.isdir():
                    raise ValueError(f"{location}: unsupported tar member type")
    return regular


def scan_bytes_from_metadata(data: bytes, display: str) -> None:
    scan_bytes(BytesIO(data), display)


def check_archive_contents(archive: Path) -> None:
    windows = archive.name.endswith(".zip")
    suffix = ".zip" if windows else ".tar.gz"
    package = archive.name[: -len(suffix)]
    binaries = [name + (".exe" if windows else "") for name in ("kiana", "kiana-rpc", "kiana-host")]
    text_paths = frozenset(RELEASE_METADATA | {f"{package}/{name}" for name in RELEASE_METADATA})
    with archive.open("rb") as file:
        members = inspect_archive(file, archive.name, archive.name, text_paths=text_paths)
    for name in sorted(RELEASE_METADATA) + binaries:
        names = members.keys() & {name, f"{package}/{name}"}
        if len(names) != 1:
            raise ValueError(f"{archive.name} must contain exactly one {name}")
        size, mode = members[names.pop()]
        if not size or (not windows and name in binaries and not mode & 0o111):
            raise ValueError(f"{archive.name} contains an invalid {name}")


def run_inspector(
    args: list[str], *, stdout=subprocess.PIPE, cwd: Path | None = None
) -> bytes:
    try:
        result = subprocess.run(
            args, stdin=subprocess.DEVNULL, stdout=stdout, stderr=subprocess.PIPE, cwd=cwd
        )
    except FileNotFoundError as error:
        raise ValueError(f"install {args[0]} to inspect release installers") from error
    if result.returncode:
        detail = result.stderr or result.stdout or b""
        message = detail.decode(errors="replace")[-2000:].strip()
        raise ValueError(f"{args[0]} inspection failed ({result.returncode}): {message}")
    return result.stdout or b""


def scan_tree(
    root: Path, *, installer: str | None = None, allow_notice: bool | None = None
) -> set[str]:
    if not root.is_dir() or root.is_symlink():
        raise ValueError(f"{root}: expected a directory")
    allow_installer_notice = bool(installer) if allow_notice is None else allow_notice
    files = set()

    def fail_walk(error):
        raise error

    for directory, dirs, names in os.walk(root, followlinks=False, onerror=fail_walk):
        for name in sorted(dirs + names):
            path = Path(directory) / name
            relative = path.relative_to(root).as_posix()
            location = f"{installer}:{relative}" if installer else relative
            member_name(relative, location)
            mode = path.lstat().st_mode
            if stat.S_ISDIR(mode):
                continue
            if installer and stat.S_ISLNK(mode):
                scan_path_text(os.readlink(path), location)
                continue
            if not stat.S_ISREG(mode):
                raise ValueError(f"{location}: expected a regular file")
            is_notice = allow_installer_notice and PurePosixPath(relative).name == "NOTICE"
            with path.open("rb") as file:
                scan_member(
                    file, relative, location, release_text=is_notice, notice=is_notice
                )
            files.add(relative)
    return files


def appimage_offset(file: BinaryIO, name: str) -> int:
    # Compute the end of the ELF runtime as type2-runtime does. Never launch
    # the AppImage to obtain the offset of its appended SquashFS.
    header = file.read(64)
    if (
        len(header) != 64
        or header[:4] != b"\x7fELF"
        or header[8:11] != b"AI\x02"
        or header[4] not in (1, 2)
        or header[5] not in (1, 2)
    ):
        raise ValueError(f"{name}: expected a type 2 AppImage")
    endian = "<" if header[5] == 1 else ">"
    is_64bit = header[4] == 2
    elf_word = "Q" if is_64bit else "I"
    table_offset, = struct.unpack_from(endian + elf_word, header, 40 if is_64bit else 32)
    entry_size, count = struct.unpack_from(endian + "HH", header, 58 if is_64bit else 46)
    if entry_size != (64 if is_64bit else 40) or not count or table_offset < 52:
        raise ValueError(f"{name}: invalid AppImage ELF section table")
    end_of_table = table_offset + entry_size * count
    file.seek(end_of_table - entry_size)
    last_entry = file.read(entry_size)
    if len(last_entry) != entry_size:
        raise ValueError(f"{name}: truncated AppImage ELF section table")
    start, length = struct.unpack_from(endian + elf_word * 2, last_entry, 24 if is_64bit else 16)
    offset = max(end_of_table, start + length)
    file.seek(offset)
    if file.read(4) != b"hsqs":
        raise ValueError(f"{name}: missing AppImage SquashFS payload")
    return offset


def inspect_deb(path: Path) -> None:
    for flag in ("--ctrl-tarfile", "--fsys-tarfile"):
        with tempfile.TemporaryFile() as payload:
            run_inspector(["dpkg-deb", flag, str(path)], stdout=payload)
            payload.seek(0)
            members = inspect_archive(
                payload,
                "payload.tar",
                path.name,
                preserve_links=True,
                allow_notice_member=flag == "--fsys-tarfile",
            )
        if not members:
            raise ValueError(f"{path.name}: empty Debian {flag} archive")


def extract_dmg(path: Path, root: Path) -> None:
    seven_zip = shutil.which("7zz") or shutil.which("7z")
    if not seven_zip:
        raise ValueError("install 7-Zip (7zz or 7z) to inspect DMG installers")
    listing = run_inspector([seven_zip, "l", "-slt", str(path)]).decode(errors="strict")
    types, separator, entries = listing.partition("\n----------\n")
    if not separator or "Type = Dmg" not in types.splitlines():
        raise ValueError(f"{path.name}: expected a DMG image")
    for line in entries.splitlines():
        if line.startswith("Path = "):
            member_name(line.removeprefix("Path = "), path.name)
    run_inspector([seven_zip, "x", "-y", "-bd", f"-o{root}", str(path)])


def extract_msi(path: Path, root: Path) -> set[str]:
    listing = run_inspector(["msiextract", "--list", str(path)]).decode(errors="strict")
    expected = {member_name(name, f"{path.name}:{name}") for name in listing.splitlines()}
    if not expected:
        raise ValueError(f"{path.name}: empty MSI file table")
    # Summary fields and installer tables can contain policy-relevant strings
    # and binary objects separate from the files installed by the MSI.
    metadata = root.parent / "metadata"
    metadata.mkdir()
    summary = run_inspector(["msiinfo", "suminfo", str(path)])
    scan_bytes_from_metadata(summary, path.name)
    tables = run_inspector(["msiinfo", "tables", str(path)]).decode(errors="strict")
    for table in tables.splitlines():
        if table in {"_SummaryInformation", "_ForceCodepage"}:
            continue
        if not re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", table):
            raise ValueError(f"{path.name}: unsafe MSI table name {table!r}")
        fields = run_inspector(["msiinfo", "export", str(path), table], cwd=metadata)
        scan_bytes_from_metadata(fields, f"{path.name}:{table}")
    scan_tree(metadata, installer=path.name, allow_notice=False)
    root.mkdir()
    run_inspector(["msiextract", "-C", str(root), str(path)])
    return expected


def inspect_installer(path: Path) -> None:
    if path.suffix == ".deb":
        inspect_deb(path)
        return
    with tempfile.TemporaryDirectory(prefix="kiana-release-check-") as temporary:
        root = Path(temporary) / "payload"
        expected = None
        if path.suffix == ".dmg":
            extract_dmg(path, root)
        elif path.suffix == ".msi":
            expected = extract_msi(path, root)
        else:
            with path.open("rb") as file:
                offset = appimage_offset(file, path.name)
                file.seek(0)
                scan_bytes(file, f"{path.name}:ELF runtime", limit=offset)
            run_inspector([
                "unsquashfs", "-no-progress", "-no-xattrs", "-strict-errors",
                "-processors", "2", "-offset", str(offset), "-dest", str(root), str(path),
            ])
        members = scan_tree(root, installer=path.name)
        if not members:
            raise ValueError(f"{path.name}: empty installer payload")
        if expected and (missing := expected - members):
            raise ValueError(f"{path.name}: incomplete MSI payload (missing {min(missing)})")
        if path.suffix == ".dmg" and not any(".app/Contents/MacOS/" in name for name in members):
            raise ValueError(f"{path.name}: no macOS application payload")


def check_required_assets(files: set[str], version: str) -> tuple[set[str], dict[str, str]]:
    archives = {name for name in files if name.endswith((".tar.gz", ".zip"))}
    accepted: set[str] = set()
    for group in PLATFORMS + OPTIONAL_PLATFORMS:
        names = {f"kiana-{version}-{platform}" for platform in group}
        present = archives & names
        if not present and group in PLATFORMS:
            raise ValueError(f"missing archive: kiana-{version}-{group[0]}")
        if len(present) > 1:
            raise ValueError(f"multiple archives for {group[0]}: {', '.join(sorted(present))}")
        accepted.update(present)
    if archives != accepted:
        raise ValueError(f"unexpected archives: {', '.join(sorted(archives - accepted))}")
    installers = {
        f"kiana-desktop-{version}-{platform}": target for platform, target in INSTALLERS.items()
    }
    other_installers = {
        name for name in files if name.lower().endswith((".appimage", ".deb", ".dmg", ".msi"))
    } - installers.keys()
    if other_installers:
        raise ValueError(f"unexpected installers: {', '.join(sorted(other_installers))}")
    required = RELEASE_METADATA | CHECKSUM_EXCLUSIONS | set(SBOMS) | installers.keys()
    required |= {f"{name}.update.json" for name in installers}
    if missing := required - files:
        raise ValueError(f"missing release assets: {', '.join(sorted(missing))}")
    return archives, installers


def check_desktop_manifest(
    path: Path, name: str, version: str, target: str, digest: str, key_id: str
) -> None:
    candidate = read_json(path)
    expected_fields = {
        "version": version.removeprefix("v"),
        "sha256": digest,
        "target_triple": target,
        "component": "kiana-desktop-shell",
        "key_id": key_id,
    }
    if not isinstance(candidate, dict) or candidate.keys() != (
        expected_fields.keys() | {"source", "kill_switch", "signature"}
    ):
        raise ValueError(f"{path.name}: unexpected Desktop update manifest fields")
    for field, expected in expected_fields.items():
        if candidate[field] != expected:
            raise ValueError(f"{path.name}: incorrect {field}")
    source = candidate["source"]
    asset_path = re.escape(f"/releases/download/{version}/{name}")
    if not isinstance(source, str) or not re.fullmatch(
        r"https://github\.com/[A-Za-z0-9._-]+/[A-Za-z0-9._-]+" + asset_path, source
    ):
        raise ValueError(f"{path.name}: update source must reference this GitHub release asset")
    if candidate["kill_switch"] is not False:
        raise ValueError(f"{path.name}: candidate kill_switch must be false")
    signature = candidate["signature"]
    if not isinstance(signature, str) or not re.fullmatch(r"[0-9a-fA-F]{128}", signature):
        raise ValueError(f"{path.name}: expected a hex Ed25519 signature")


def check_release(directory: Path) -> tuple[int, int]:
    if not directory.is_dir() or directory.is_symlink():
        raise ValueError(f"{directory}: expected a release directory")
    directory = directory.absolute()
    files = set()
    for path in directory.iterdir():
        member_name(path.name, path.name)
        if not ASSET_NAME.fullmatch(path.name) or not stat.S_ISREG(path.lstat().st_mode):
            raise ValueError(f"{path.name}: expected a regular release file with a safe name")
        files.add(path.name)

    manifest = read_json(directory / "manifest.json")
    if (
        not isinstance(manifest, dict)
        or type(manifest.get("schemaVersion")) is not int
        or manifest["schemaVersion"] != 1
    ):
        raise ValueError("manifest schemaVersion must be 1")
    version = manifest.get("version")
    if not isinstance(version, str) or TAG.fullmatch(version) is None:
        raise ValueError("manifest version must be a release tag")
    key_id = manifest.get("keyId")
    if not isinstance(key_id, str) or not re.fullmatch(r"[A-Za-z0-9._-]{1,128}", key_id):
        raise ValueError("manifest keyId must identify a release signing key")
    archives, installers = check_required_assets(files, version)
    checksums = read_checksums(directory / "SHA256SUMS")
    expected_names = files - CHECKSUM_EXCLUSIONS
    if checksums.keys() != expected_names:
        missing = ", ".join(sorted(expected_names - checksums.keys())) or "none"
        extra = ", ".join(sorted(checksums.keys() - expected_names)) or "none"
        raise ValueError(f"SHA256SUMS coverage mismatch (missing: {missing}; unexpected: {extra})")
    artifacts = manifest.get("artifacts")
    if not isinstance(artifacts, dict) or not all(
        isinstance(digest, str) and re.fullmatch(r"[0-9a-fA-F]{64}", digest)
        for digest in artifacts.values()
    ):
        raise ValueError("manifest artifacts must map archive names to SHA256 digests")
    if {name: digest.lower() for name, digest in artifacts.items()} != {
        name: checksums[name] for name in archives
    }:
        raise ValueError("manifest archives do not match SHA256SUMS")
    if manifest.get("distribution") != checksums:
        raise ValueError("manifest distribution does not match SHA256SUMS")
    for name, target in installers.items():
        check_desktop_manifest(
            directory / f"{name}.update.json", name, version, target, checksums[name], key_id
        )

    for path in sorted(directory.iterdir()):
        name = path.name
        if name in checksums and sha256(path) != checksums[name]:
            raise ValueError(f"SHA256 mismatch for {name}")
        if name in archives:
            check_archive_contents(path)
        elif name in installers:
            inspect_installer(path)
        else:
            with path.open("rb") as file:
                scan_member(file, name, name, notice=name == "NOTICE")

    for name in RELEASE_METADATA:
        if not (directory / name).read_text(encoding="utf-8").strip():
            raise ValueError(f"{name} is empty")
    for name in SBOMS:
        sbom = read_json(directory / name)
        if not isinstance(sbom, dict) or sbom.get("bomFormat") != "CycloneDX" or not sbom.get("components"):
            raise ValueError(f"{name}: expected a CycloneDX JSON SBOM with components")
    if (directory / "manifest.json.sig").stat().st_size != 64:
        raise ValueError("manifest.json.sig must be a raw 64-byte Ed25519 signature")
    return len(archives), len(installers)


def self_test() -> int:
    import unittest
    from unittest.mock import patch

    class ReleaseChecks(unittest.TestCase):
        version = "v1.0.0"
        key_id = "fixture-release-key"

        def setUp(self):
            temporary = tempfile.TemporaryDirectory()
            self.addCleanup(temporary.cleanup)
            self.directory = Path(temporary.name)
            self.archives = [f"kiana-{self.version}-{group[0]}" for group in PLATFORMS]
            self.installers = {
                f"kiana-desktop-{self.version}-{suffix}": target
                for suffix, target in INSTALLERS.items()
            }
            for name in self.archives:
                self.write_archive(name)
            for name, target in self.installers.items():
                # Native installers use external readers. Mock that boundary in
                # these portable fixtures and assert all five are dispatched.
                (self.directory / name).write_bytes(b"installer")
                candidate = {
                    "version": self.version.removeprefix("v"),
                    "source": f"https://github.com/kiana/kiana/releases/download/{self.version}/{name}",
                    "sha256": sha256(self.directory / name),
                    "kill_switch": False,
                    "target_triple": target,
                    "component": "kiana-desktop-shell",
                    "key_id": self.key_id,
                    "signature": "0" * 128,
                }
                self.write_json(f"{name}.update.json", candidate)
            for name in SBOMS:
                (self.directory / name).write_text(
                    '{"bomFormat":"CycloneDX","components":[{"name":"fixture"}]}', encoding="utf-8"
                )
            for name in RELEASE_METADATA:
                data = "Attribution: https://opencode.ai/" if name == "NOTICE" else "Release text"
                (self.directory / name).write_text(data, encoding="utf-8")
            (self.directory / "manifest.json.sig").write_bytes(bytes(64))
            self.write_integrity_files()

        def write_json(self, name, contents):
            (self.directory / name).write_text(json.dumps(contents), encoding="utf-8")

        def write_archive(self, name, extra=None, *, omit=None):
            windows = name.endswith(".zip")
            suffix = ".zip" if windows else ".tar.gz"
            package = name.removesuffix(suffix)
            contents = {
                f"{package}/{base}{'.exe' if windows else ''}": b"binary"
                for base in ("kiana", "kiana-rpc", "kiana-host")
                if base != omit
            }
            contents.update({f"{package}/{base}": b"Release text" for base in RELEASE_METADATA})
            contents[f"{package}/NOTICE"] = b"Attribution https://opencode.ai/"
            contents.update(extra or {})
            file = self.directory / name
            if windows:
                with zipfile.ZipFile(file, "w", compression=zipfile.ZIP_DEFLATED) as archive:
                    for member, data in contents.items():
                        archive.writestr(member, data)
            else:
                with tarfile.open(file, "w:gz") as archive:
                    for member, data in contents.items():
                        entry = tarfile.TarInfo(member)
                        entry.size = len(data)
                        entry.mode = 0o755
                        archive.addfile(entry, BytesIO(data))

        def write_integrity_files(self):
            checksums = {
                path.name: sha256(path)
                for path in sorted(self.directory.iterdir())
                if path.name not in CHECKSUM_EXCLUSIONS
            }
            (self.directory / "SHA256SUMS").write_text(
                "".join(f"{digest}  {name}\n" for name, digest in checksums.items()), encoding="ascii"
            )
            self.write_json("manifest.json", {
                "schemaVersion": 1,
                "version": self.version,
                "keyId": self.key_id,
                "artifacts": {name: checksums[name] for name in self.archives},
                "distribution": checksums,
            })

        def check(self):
            with patch(f"{__name__}.inspect_installer") as inspect:
                result = check_release(self.directory)
                self.assertEqual(
                    {called.args[0].name for called in inspect.call_args_list}, set(self.installers)
                )
                return result

        def test_compliant_release_and_notice(self):
            self.assertEqual(self.check(), (4, 5))

        def test_reference_project_in_tar(self):
            self.write_archive(self.archives[0], {"reference_project/NOTICE": b"attribution"})
            self.write_integrity_files()
            with self.assertRaisesRegex(ValueError, "forbidden reference_project path"):
                self.check()

        def test_opencode_in_zip_contents(self):
            self.write_archive(self.archives[-1], {"runtime.js": b"https://OpenCode.ai/api"})
            self.write_integrity_files()
            with self.assertRaisesRegex(ValueError, r"runtime\.js: forbidden marker opencode\.ai"):
                self.check()

        def test_utf16_marker_spanning_blocks(self):
            data = b"\0" * (BLOCK_SIZE - 3) + "sentry.io".encode("utf-16-le")
            with self.assertRaisesRegex(ValueError, r"forbidden marker sentry\.io"):
                scan_bytes(BytesIO(data), "compiled binary")

        def test_nested_archive(self):
            buffer = BytesIO()
            with zipfile.ZipFile(buffer, "w") as archive:
                archive.writestr("desktop.js", b"import '@opencode/client'")
            self.write_archive(self.archives[0], {"payload.zip": buffer.getvalue()})
            self.write_integrity_files()
            with self.assertRaisesRegex(ValueError, r"desktop\.js: forbidden marker @opencode/"):
                self.check()

        def test_missing_host(self):
            self.write_archive(self.archives[0], omit="kiana-host")
            self.write_integrity_files()
            with self.assertRaisesRegex(ValueError, "must contain exactly one kiana-host"):
                self.check()

        def test_tampered_archive(self):
            with (self.directory / self.archives[0]).open("ab") as archive:
                archive.write(b"tamper")
            with self.assertRaisesRegex(ValueError, "SHA256 mismatch"):
                self.check()

        def test_incomplete_checksum_coverage(self):
            (self.directory / "unlisted.txt").write_bytes(b"unlisted")
            with self.assertRaisesRegex(ValueError, "coverage mismatch .*unlisted"):
                self.check()

        def test_duplicate_checksum(self):
            path = self.directory / "SHA256SUMS"
            first_line = path.read_bytes().splitlines(keepends=True)[0]
            with path.open("ab") as sums:
                sums.write(first_line)
            with self.assertRaisesRegex(ValueError, "duplicate checksum"):
                self.check()

        def test_unsigned_distribution_entry_cannot_diverge(self):
            path = self.directory / "manifest.json"
            manifest = read_json(path)
            manifest["distribution"]["LICENSE"] = "0" * 64
            self.write_json(path.name, manifest)
            with self.assertRaisesRegex(ValueError, "manifest distribution does not match"):
                self.check()

        def test_desktop_update_digest_must_match_installer(self):
            name = f"{next(iter(self.installers))}.update.json"
            candidate = read_json(self.directory / name)
            candidate["sha256"] = "0" * 64
            self.write_json(name, candidate)
            self.write_integrity_files()
            with self.assertRaisesRegex(ValueError, "incorrect sha256"):
                self.check()

        def test_standalone_payload_scan(self):
            with tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                (root / "bundle.js").write_bytes(b"https://sentry.io")
                with self.assertRaisesRegex(ValueError, r"bundle\.js: forbidden marker sentry\.io"):
                    scan_tree(root)

        def test_desktop_installer_notice_compliance(self):
            with tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                resources = root / "Contents" / "Resources"
                resources.mkdir(parents=True)
                (resources / "LICENSE").write_text("MIT License\n", encoding="utf-8")
                (resources / "NOTICE").write_text(
                    "Attribution: https://opencode.ai/\n", encoding="utf-8"
                )
                installer = "kiana-desktop-v1.0.0-macos-aarch64.dmg"
                members = scan_tree(root, installer=installer)
                self.assertIn("Contents/Resources/NOTICE", members)
                with self.assertRaisesRegex(ValueError, r"NOTICE: forbidden marker opencode\.ai"):
                    scan_tree(root)
                with self.assertRaisesRegex(ValueError, r"NOTICE: forbidden marker opencode\.ai"):
                    scan_tree(root, installer=installer, allow_notice=False)
                (resources / "NOTICE").write_text("   \n", encoding="utf-8")
                with self.assertRaisesRegex(ValueError, r"NOTICE: empty release metadata"):
                    scan_tree(root, installer=installer)
                (resources / "NOTICE").write_text(
                    "Attribution: https://opencode.ai/\n", encoding="utf-8"
                )
                (resources / "app.js").write_text("https://opencode.ai/api", encoding="utf-8")
                with self.assertRaisesRegex(ValueError, r"app\.js: forbidden marker opencode\.ai"):
                    scan_tree(root, installer=installer)

            payload = BytesIO()
            with tarfile.open(fileobj=payload, mode="w") as archive:
                for member, data in (
                    ("usr/lib/Kiana Desktop/NOTICE", b"Attribution: https://opencode.ai/\n"),
                    ("usr/lib/Kiana Desktop/LICENSE", b"MIT License\n"),
                ):
                    entry = tarfile.TarInfo(member)
                    entry.size = len(data)
                    archive.addfile(entry, BytesIO(data))
            payload.seek(0)
            members = inspect_archive(
                payload, "payload.tar", "kiana-desktop-v1.0.0-linux-x86_64.deb",
                preserve_links=True, allow_notice_member=True,
            )
            self.assertIn("usr/lib/Kiana Desktop/NOTICE", members)
            payload.seek(0)
            with self.assertRaisesRegex(ValueError, r"NOTICE: forbidden marker opencode\.ai"):
                inspect_archive(
                    payload, "payload.tar", "kiana-desktop-v1.0.0-linux-x86_64.deb",
                    preserve_links=True, allow_notice_member=False,
                )

    suite = unittest.defaultTestLoader.loadTestsFromTestCase(ReleaseChecks)
    return 0 if unittest.TextTestRunner(verbosity=2).run(suite).wasSuccessful() else 1


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, nargs="?", help=argparse.SUPPRESS)
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--dir", type=Path, help="check a complete release directory")
    modes.add_argument("--scan-dir", type=Path, help="scan a payload directory for forbidden markers")
    modes.add_argument("--self-test", action="store_true", help="run temporary release fixture tests")
    args = parser.parse_args()
    if args.directory and (args.dir or args.scan_dir or args.self_test):
        parser.error("use only one check mode")
    if args.self_test:
        return self_test()
    directory = args.dir or args.directory
    if directory is None and args.scan_dir is None:
        parser.error("--dir, --scan-dir, or --self-test is required")
    try:
        if args.scan_dir is not None:
            count = len(scan_tree(args.scan_dir))
            if not count:
                raise ValueError(f"{args.scan_dir}: empty payload directory")
            print(f"Scanned {count} files in {args.scan_dir}")
        else:
            archives, installers = check_release(directory)
            print(f"Verified {archives} release archives and {installers} installers in {directory}")
    except (ValueError, OSError, EOFError, OverflowError, RuntimeError, tarfile.TarError, zipfile.BadZipFile) as error:
        print(f"check_release_artifacts: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())

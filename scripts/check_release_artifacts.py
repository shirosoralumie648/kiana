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
import sys
import tarfile
import tempfile
from typing import IO
import xml.etree.ElementTree as ET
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
VSIX_SBOM = "sbom-vscode.cdx.json"
SBOMS = ("sbom-rust.cdx.json", "sbom-sdk-typescript.cdx.json", VSIX_SBOM)
RELEASE_METADATA = {"CHANGELOG.md", "LICENSE", "NOTICE"}
CODEX_METADATA = {"CODEX-LICENSE", "CODEX-NOTICE", "CODEX-REVISION"}
ARCHIVE_METADATA = RELEASE_METADATA | CODEX_METADATA
BINARIES = ("kiana", "kiana-codex")
MULTICALL_MARKER = "KIANA-MULTICALL"
MULTICALL_FORMAT = b"kiana-rpc\nkiana-host\n"
# Decimal MB. Inspect the on-disk asset before expanding it. The Linux
# budget is intentionally smaller than the old two-copy CLI alone.
LINUX_MAX_BYTES = 120_000_000
OTHER_MAX_BYTES = 160_000_000
CODEX_MAX_BYTES = 380_000_000
CLOUD_MAX_BYTES = 60_000_000
CLOUD_REQUIRED = (
    "VERSION", "package.json", "wrangler.toml", "README.md", "LICENSE", "NOTICE",
    "build/index.js", "build/index_bg.wasm", "scripts/deploy.mjs", "scripts/doctor.mjs",
    "scripts/wrangler.mjs", "scripts/vapid.mjs", "scripts/node.mjs", "scripts/model-catalog.mjs",
    "scripts/worker-cpu.mjs",
)
CHECKSUM_EXCLUSIONS = {"SHA256SUMS", "manifest.json", "manifest.json.sig"}
TAR_SUFFIXES = (".tar", ".tar.gz", ".tar.bz2", ".tar.xz", ".tgz", ".tbz2", ".txz")
BLOCK_SIZE = 1024 * 1024
# OpenCode Go is a supported Kiana model provider. Keep its official API host
# available in release binaries while still rejecting bundled OpenCode SDKs and
# Sentry telemetry endpoints.
FORBIDDEN_TEXT = ("@opencode/", "sentry.io")
FORBIDDEN_BYTES = {
    marker.encode(encoding): marker
    for marker in FORBIDDEN_TEXT
    for encoding in ("ascii", "utf-16-le", "utf-16-be")
}
SYMBOL_PLATFORMS = ("linux-x86_64", "macos-aarch64", "macos-x86_64", "windows-x86_64")
BUILD_ID = re.compile(r"[A-Za-z0-9][A-Za-z0-9._+-]{0,63}")
SYMBOL_METADATA = frozenset({"BUILD-ID", "platform"})
# 构建机私人路径不得出现在调试信息里；按小写流式扫描，兼容 UTF-16。
PRIVATE_PATH_TEXT = ("/home/runner", "/users/runner", "d:\\a\\", "c:\\users\\runneradmin", "runner/work")
PRIVATE_PATH_BYTES = {
    marker.encode(encoding): marker
    for marker in PRIVATE_PATH_TEXT
    for encoding in ("ascii", "utf-16-le", "utf-16-be")
}
MARKER_OVERLAP = max(map(len, (*FORBIDDEN_BYTES, *PRIVATE_PATH_BYTES))) - 1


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


def metadata_line(text: str) -> str | None:
    """Strip at most one trailing line ending; reject any other surrounding whitespace."""
    if text.endswith("\r\n"):
        text = text[:-2]
    elif text.endswith("\n"):
        text = text[:-1]
    if "\n" in text or "\r" in text or text != text.strip():
        return None
    return text


def scan_path_text(path: str, display: str) -> None:
    parts = path.replace("\\", "/").casefold().split("/")
    if "reference_project" in parts:
        raise ValueError(f"{display}: forbidden reference_project path")
    for marker in FORBIDDEN_TEXT:
        if marker in path.casefold():
            raise ValueError(f"{display}: forbidden marker {marker}")
    for marker in PRIVATE_PATH_TEXT:
        if marker in path.casefold():
            raise ValueError(f"{display}: private build path {marker}")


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
    file: IO[bytes], display: str, *, limit: int | None = None, notice: bool = False,
    private_paths: bool = False,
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
            if private_paths:
                for needle, marker in PRIVATE_PATH_BYTES.items():
                    if needle in chunk:
                        raise ValueError(f"{display}: private build path {marker}")
            tail = chunk[-MARKER_OVERLAP:]
        if limit is not None:
            limit -= len(block)
    return nonblank


def scan_member(
    file: IO[bytes],
    name: str,
    display: str,
    depth: int = 0,
    *,
    release_text: bool = False,
    notice: bool = False,
    private_paths: bool = False,
) -> None:
    lowered = name.lower()
    if not lowered.endswith((".zip", ".vsix", *TAR_SUFFIXES)):
        nonblank = scan_bytes(file, display, notice=notice, private_paths=private_paths)
        if release_text and not nonblank:
            raise ValueError(f"{display}: empty release metadata")
        return
    if depth >= 8:
        raise ValueError(f"{display}: archive nesting exceeds eight levels")
    # Nested streams from a tar or ZIP may be non-seekable.
    with tempfile.TemporaryFile() as nested:
        shutil.copyfileobj(file, nested, BLOCK_SIZE)
        nested.seek(0)
        inspect_archive(nested, lowered, display, depth + 1, private_paths=private_paths)


def inspect_archive(
    file: IO[bytes],
    name: str,
    display: str,
    depth: int = 0,
    *,
    text_paths: frozenset[str] = frozenset(),
    private_paths: bool = False,
) -> dict[str, tuple[int, int]]:
    """Return sizes and modes of regular members after checking every entry."""
    regular = {}
    seen: set[str] = set()

    def check_name(raw_name: str) -> str:
        normalized = member_name(raw_name, f"{display}:{raw_name}")
        # Portable release archives can be unpacked on a case-insensitive disk.
        key = normalized.casefold()
        if key in seen:
            raise ValueError(f"{display}: duplicate archive member {raw_name!r}")
        seen.add(key)
        return normalized

    def check_member(member: IO[bytes], normalized: str, location: str) -> None:
        release_text = normalized in text_paths
        is_notice = release_text and PurePosixPath(normalized).name == "NOTICE"
        scan_member(
            member, normalized, location, depth,
            release_text=release_text or is_notice,
            notice=is_notice,
            private_paths=private_paths,
        )

    if name.endswith((".zip", ".vsix")):
        with zipfile.ZipFile(file) as archive:
            scan_bytes_from_metadata(archive.comment, display, private_paths=private_paths)
            for entry in archive.infolist():
                normalized = check_name(entry.orig_filename)
                location = f"{display}:{normalized}"
                scan_bytes_from_metadata(entry.comment, location, private_paths=private_paths)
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
                elif not entry.isdir():
                    raise ValueError(f"{location}: unsupported tar member type")
    return regular


def scan_bytes_from_metadata(data: bytes, display: str, *, private_paths: bool = False) -> None:
    scan_bytes(BytesIO(data), display, private_paths=private_paths)


def check_archive_contents(archive: Path) -> None:
    windows = archive.name.endswith(".zip")
    suffix = ".zip" if windows else ".tar.gz"
    package = archive.name[: -len(suffix)]
    codex = package.startswith("kiana-codex-")
    limit = CODEX_MAX_BYTES if codex else LINUX_MAX_BYTES if "-linux-" in package else OTHER_MAX_BYTES
    size = archive.stat().st_size
    if size >= limit:
        raise ValueError(f"{archive.name}: {size} bytes exceeds package budget (must be < {limit})")
    binaries = [("kiana-codex" if codex else "kiana") + (".exe" if windows else "")]
    metadata = ARCHIVE_METADATA if codex else RELEASE_METADATA | {MULTICALL_MARKER}
    text_paths = frozenset(metadata | {f"{package}/{name}" for name in metadata})
    with archive.open("rb") as file:
        members = inspect_archive(file, archive.name, archive.name, text_paths=text_paths)
    directories = set()
    for name in sorted(metadata) + binaries:
        names = members.keys() & {name, f"{package}/{name}"}
        if len(names) != 1:
            raise ValueError(f"{archive.name} must contain exactly one {name}")
        member = names.pop()
        directories.add(PurePosixPath(member).parent)
        size, mode = members[member]
        if not size or (not windows and name in binaries and not mode & 0o111):
            raise ValueError(f"{archive.name} contains an invalid {name}")
    if len(directories) != 1:
        raise ValueError(f"{archive.name} must keep all binaries and release metadata together")
    parent = directories.pop()
    expected = {str(parent / name) for name in metadata.union(binaries)}
    if members.keys() != expected:
        raise ValueError(f"{archive.name} unexpected payload files: {sorted(members.keys() - expected)}")
    if not codex:
        marker = str(parent / MULTICALL_MARKER)
        if members[marker][0] != len(MULTICALL_FORMAT):
            raise ValueError(f"{archive.name}: invalid {MULTICALL_MARKER} length")
        if windows:
            with zipfile.ZipFile(archive) as bundle:
                content = bundle.read(marker)
        else:
            with tarfile.open(archive, "r:gz") as bundle:
                member = bundle.extractfile(marker)
                if member is None:
                    raise ValueError(f"{archive.name}: cannot read {MULTICALL_MARKER}")
                content = member.read()
        if content != MULTICALL_FORMAT:
            raise ValueError(f"{archive.name}: invalid {MULTICALL_MARKER}")


def symbol_assets(version: str) -> set[str]:
    return {
        f"kiana-{version}-{platform}.symbols.{'zip' if platform.startswith('windows-') else 'tar.gz'}"
        for platform in SYMBOL_PLATFORMS
    }


def symbol_platform(name: str) -> str | None:
    for platform in SYMBOL_PLATFORMS:
        suffix = ".zip" if platform.startswith("windows-") else ".tar.gz"
        if name.endswith(f"-{platform}.symbols{suffix}"):
            return platform
    return None


def read_archive_member(path: Path, name: str) -> bytes:
    if path.name.endswith(".zip"):
        with zipfile.ZipFile(path) as archive:
            return archive.read(name)
    with tarfile.open(path, "r:gz") as archive:
        member = archive.extractfile(name)
        if member is None:
            raise ValueError(f"{path.name}: cannot read {name}")
        return member.read()


def check_symbol_archive(path: Path, version: str | None = None, *, build_id: str | None = None) -> str:
    """Validate one symbol bundle and return the build identifier it records."""
    name = path.name
    platform = symbol_platform(name)
    if platform is None:
        raise ValueError(f"{name}: unexpected symbol archive name")
    if version is not None and name not in symbol_assets(version):
        raise ValueError(f"{name}: symbol archive does not match {version}")
    with path.open("rb") as file:
        members = inspect_archive(file, name, name, text_paths=SYMBOL_METADATA, private_paths=True)
    if not SYMBOL_METADATA.issubset(members):
        missing = ", ".join(sorted(SYMBOL_METADATA - members.keys()))
        raise ValueError(f"{name}: missing symbol metadata: {missing}")
    debug = sorted(set(members) - SYMBOL_METADATA)
    if not debug:
        raise ValueError(f"{name}: missing symbol files")
    for member in debug:
        parts = PurePosixPath(member).parts
        if platform.startswith("windows-"):
            allowed = len(parts) == 1 and parts[0].lower().endswith(".pdb")
        elif platform.startswith("macos-"):
            allowed = len(parts) > 1 and parts[0].endswith(".dSYM")
        else:
            allowed = len(parts) == 1 and parts[0].lower().endswith((".debug", ".dwp"))
        if not allowed:
            raise ValueError(f"{name}: unexpected symbol member {member}")
        if not members[member][0]:
            raise ValueError(f"{name}: empty symbol member {member}")
    if platform.startswith("macos-"):
        dwarf = [
            member for member in debug
            if "/Contents/Resources/DWARF/" in member and members[member][0]
        ]
        if not dwarf:
            raise ValueError(f"{name}: missing DWARF members in the dSYM")
    value = metadata_line(read_archive_member(path, "BUILD-ID").decode("utf-8", "strict"))
    if value is None or not BUILD_ID.fullmatch(value):
        raise ValueError(f"{name}: invalid BUILD-ID")
    if build_id is not None and value != build_id:
        raise ValueError(f"{name}: BUILD-ID {value!r} does not match expected {build_id!r}")
    recorded = metadata_line(read_archive_member(path, "platform").decode("utf-8", "strict"))
    if recorded != platform:
        raise ValueError(f"{name}: platform {recorded!r} does not match {platform}")
    return value


def scan_tree(root: Path) -> set[str]:
    if not root.is_dir() or root.is_symlink():
        raise ValueError(f"{root}: expected a directory")
    files = set()

    def fail_walk(error):
        raise error

    for directory, dirs, names in os.walk(root, followlinks=False, onerror=fail_walk):
        for name in sorted(dirs + names):
            path = Path(directory) / name
            relative = path.relative_to(root).as_posix()
            member_name(relative, relative)
            mode = path.lstat().st_mode
            if stat.S_ISDIR(mode):
                continue
            if not stat.S_ISREG(mode):
                raise ValueError(f"{relative}: expected a regular file")
            with path.open("rb") as file:
                scan_member(file, relative, relative)
            files.add(relative)
    return files


def check_vsix(path: Path) -> dict:
    """Inspect the complete dependency-free extension before signing its digest."""
    required = frozenset({
        "extension.vsixmanifest", "[Content_Types].xml", "extension/package.json",
        "extension/extension.js", "extension/readme.md", "extension/LICENSE.txt",
    })
    with path.open("rb") as file:
        members = inspect_archive(file, path.name, path.name, text_paths=required)
    if members.keys() != required:
        raise ValueError(f"{path.name}: unexpected or missing VSIX files: {sorted(members.keys() ^ required)}")
    with zipfile.ZipFile(path) as archive:
        package = json.loads(archive.read("extension/package.json"), object_pairs_hook=unique_object)
        try:
            manifest = ET.fromstring(archive.read("extension.vsixmanifest"))
        except ET.ParseError as error:
            raise ValueError(f"{path.name}: invalid VSIX manifest") from error
    version = package.get("version") if isinstance(package, dict) else None
    if not isinstance(version, str) or not re.fullmatch(r"\d+\.\d+\.\d+", version):
        raise ValueError(f"{path.name}: invalid extension version")
    identity = manifest.find("{*}Metadata/{*}Identity")
    expected = {"Id": "kiana-vscode", "Publisher": "kiana", "Version": version}
    if (path.name != f"kiana-vscode-{version}.vsix" or identity is None
            or any(identity.get(key) != value for key, value in expected.items())
            or package.get("name") != expected["Id"] or package.get("publisher") != expected["Publisher"]
            or package.get("main") != "./extension.js"):
        raise ValueError(f"{path.name}: incorrect VSIX identity or entrypoint")
    if any(package.get(key) for key in ("dependencies", "optionalDependencies", "extensionDependencies")):
        raise ValueError(f"{path.name}: the standalone VSIX must have no runtime dependencies")
    contributes = package.get("contributes")
    commands = contributes.get("commands") if isinstance(contributes, dict) else None
    if (not isinstance(commands, list) or not {"kiana.openAgent", "kiana.openWork"}.issubset(
        entry.get("command") for entry in commands if isinstance(entry, dict)
    )):
        raise ValueError(f"{path.name}: missing Agent or Work command")
    return {
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
        "version": 1,
        "components": [{
            "type": "application", "name": package["name"], "version": version,
            "hashes": [{"alg": "SHA-256", "content": sha256(path)}],
        }],
    }


def ide_packages(version: str) -> set[str]:
    base = version.removeprefix("v").split("-", 1)[0].split("+", 1)[0]
    return {f"kiana-ide-{base}-{suffix}" for suffix in (
        "linux-x86_64.deb", "macos-aarch64.dmg", "macos-x86_64.dmg", "windows-x86_64.exe"
    )}


def ide_assets(version: str) -> set[str]:
    packages = ide_packages(version)
    return packages | {name + ".sha256" for name in packages}


def cloud_asset(version: str) -> str:
    base = version.removeprefix("v").split("-", 1)[0].split("+", 1)[0]
    return f"kiana-cloud-{base}.tar.gz"


def check_cloud_archive(path: Path, version: str) -> None:
    """Validate the Node-only account service archive shipped in the release."""
    base = version.removeprefix("v").split("-", 1)[0].split("+", 1)[0]
    top = f"kiana-cloud-{base}"
    size = path.stat().st_size
    if size >= CLOUD_MAX_BYTES:
        raise ValueError(f"{path.name}: {size} bytes exceeds package budget (must be < {CLOUD_MAX_BYTES})")
    with path.open("rb") as file:
        members = inspect_archive(file, path.name, path.name)
    prefix = f"{top}/"
    if not members or any(not name.startswith(prefix) for name in members):
        raise ValueError(f"{path.name}: cloud archive must keep all files under {top}/")
    relative = {name[len(prefix):] for name in members}
    for name in relative:
        parts = name.split("/")
        if any(part in ("node_modules", "target") for part in parts):
            raise ValueError(f"{path.name}: forbidden cloud package path {name}")
        if parts[-1] in ("Cargo.toml", "Cargo.lock") or name.endswith((".test.mjs", ".spec.mjs")):
            raise ValueError(f"{path.name}: forbidden cloud package path {name}")
    missing = [name for name in CLOUD_REQUIRED if name not in relative]
    if not any(name.startswith("web/") for name in relative):
        missing.append("web/")
    if not any(name.startswith("migrations/") for name in relative):
        missing.append("migrations/")
    if missing:
        raise ValueError(f"{path.name}: missing cloud package files: {', '.join(missing)}")
    with tarfile.open(path, "r:gz") as archive:
        def read(name: str) -> bytes:
            member = archive.extractfile(f"{prefix}{name}")
            if member is None:
                raise ValueError(f"{path.name}: cannot read cloud package file {name}")
            return member.read()
        if read("VERSION").decode("utf-8", "replace").strip() != base:
            raise ValueError(f"{path.name}: cloud VERSION does not match {base}")
        package = json.loads(read("package.json"), object_pairs_hook=unique_object)
        if not isinstance(package, dict) or package.get("name") != "kiana-cloud":
            raise ValueError(f"{path.name}: invalid cloud package.json")
        if package.get("private") is not True or package.get("type") != "module" or package.get("version") != base:
            raise ValueError(f"{path.name}: invalid cloud package.json")
        scripts = package.get("scripts")
        if (not isinstance(scripts, dict)
                or scripts.get("deploy:setup") != "node scripts/deploy.mjs"
                or scripts.get("doctor") != "node scripts/doctor.mjs"):
            raise ValueError(f"{path.name}: invalid cloud package.json scripts")
        if package.get("wranglerVersion") != "4.176.0":
            raise ValueError(f"{path.name}: cloud package.json wranglerVersion must be 4.176.0")
        wrangler = read("wrangler.toml").decode("utf-8", "replace")
    if re.search(
        r"""^\s*\[\[?\s*["']?build["']?(?:\s*\.\s*[^\]]*?)?\s*\]\]?\s*(?:#.*)?$""",
        wrangler,
        re.MULTILINE,
    ):
        raise ValueError(f"{path.name}: cloud wrangler.toml must not contain a [build] section")
    if not re.search(r'^\s*main\s*=\s*"build/index\.js"', wrangler, re.MULTILINE):
        raise ValueError(f"{path.name}: cloud wrangler.toml must point main at build/index.js")


def check_ide_package(path: Path) -> None:
    """Validate the per-platform checksum before trusting the combined manifest."""
    if read_checksums(path.with_name(path.name + ".sha256")) != {path.name: sha256(path)}:
        raise ValueError(f"{path.name}: IDE checksum mismatch")
    with path.open("rb") as payload:
        if path.suffix == ".dmg":
            if path.stat().st_size < 512:
                raise ValueError(f"{path.name}: truncated disk image")
            payload.seek(-512, 2)
        magic = {".deb": b"!<arch>\ndebian-binary", ".dmg": b"koly", ".exe": b"MZ"}[path.suffix]
        if payload.read(len(magic)) != magic:
            raise ValueError(f"{path.name}: invalid IDE installer format")


def check_required_assets(files: set[str], version: str, *, signed: bool = True) -> tuple[set[str], str]:
    symbols = symbol_assets(version)
    cloud = cloud_asset(version)
    archives = {
        name
        for name in files
        if name.endswith((".tar.gz", ".zip")) and name not in symbols and name != cloud
    }
    accepted: set[str] = set()
    for group in PLATFORMS + OPTIONAL_PLATFORMS:
        names = {f"kiana-{version}-{platform}" for platform in group}
        present = archives & names
        if not present and group in PLATFORMS:
            raise ValueError(f"missing archive: kiana-{version}-{group[0]}")
        if len(present) > 1:
            raise ValueError(f"multiple archives for {group[0]}: {', '.join(sorted(present))}")
        for main in present:
            optional = main.replace("kiana-", "kiana-codex-", 1)
            if optional not in archives:
                raise ValueError(f"missing archive: {optional}")
            accepted.update((main, optional))
    if archives != accepted:
        raise ValueError(f"unexpected archives: {', '.join(sorted(archives - accepted))}")
    base = version.removeprefix("v").split("-", 1)[0].split("+", 1)[0]
    vsix = f"kiana-vscode-{base}.vsix"
    for name in files - {vsix} - ide_assets(version):
        if name.startswith("kiana-ide-") or name.lower().endswith(
            (".appimage", ".deb", ".dmg", ".exe", ".msi", ".update.json", ".vsix")
        ):
            raise ValueError(f"unexpected desktop asset: {name}")
    required = (
        RELEASE_METADATA | CHECKSUM_EXCLUSIONS | set(SBOMS) | {vsix} | ide_assets(version) | symbols | {cloud}
    )
    if not signed:
        required.remove("manifest.json.sig")
        if "manifest.json.sig" in files:
            raise ValueError("unexpected signature in an unsigned candidate or a GitHub-only release")
    if missing := required - files:
        raise ValueError(f"missing release assets: {', '.join(sorted(missing))}")
    return archives, vsix


def check_release(directory: Path, *, candidate: bool = False, github_only: bool = False) -> tuple[int, int]:
    """Check payload structure. Authenticity requires the trusted key or a GitHub attestation.

    Only the workflow selects an alternate policy. The manifest must never be
    able to opt itself out of the default signed-release checks.
    """
    if candidate and github_only:
        raise ValueError("choose exactly one release verification mode")
    signed = not (candidate or github_only)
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
    if github_only or (candidate and key_id is None):
        if manifest.get("verification") != "github" or "keyId" not in manifest or key_id is not None:
            raise ValueError("expected a GitHub-only release manifest without a signing key")
    elif not isinstance(key_id, str) or not re.fullmatch(r"[A-Za-z0-9._-]{1,128}", key_id):
        raise ValueError("manifest keyId must identify a release signing key")
    archives, vsix = check_required_assets(files, version, signed=signed)
    symbols = symbol_assets(version)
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

    symbol_ids = {}
    for path in sorted(directory.iterdir()):
        name = path.name
        if name in checksums and sha256(path) != checksums[name]:
            raise ValueError(f"SHA256 mismatch for {name}")
        if name in archives:
            check_archive_contents(path)
        elif name in symbols:
            symbol_ids[name] = check_symbol_archive(path, version=version)
        elif name == cloud_asset(version):
            check_cloud_archive(path, version)
        elif name in ide_packages(version):
            check_ide_package(path)
        elif name == vsix:
            if check_vsix(path) != read_json(directory / VSIX_SBOM):
                raise ValueError(f"{name}: extension SBOM does not match the VSIX")
        else:
            with path.open("rb") as file:
                scan_member(file, name, name, notice=name == "NOTICE")

    if len(set(symbol_ids.values())) != len(symbol_ids):
        raise ValueError("symbol archives must carry distinct build identifiers")

    for name in RELEASE_METADATA:
        if not (directory / name).read_text(encoding="utf-8").strip():
            raise ValueError(f"{name} is empty")
    for name in SBOMS:
        sbom = read_json(directory / name)
        if not isinstance(sbom, dict) or sbom.get("bomFormat") != "CycloneDX" or not sbom.get("components"):
            raise ValueError(f"{name}: expected a CycloneDX JSON SBOM with components")
    if signed and (directory / "manifest.json.sig").stat().st_size != 64:
        raise ValueError("manifest.json.sig must be a raw 64-byte Ed25519 signature")
    return len(archives), 1


def self_test() -> int:
    import unittest

    class ReleaseChecks(unittest.TestCase):
        version = "v1.0.0"
        key_id = "fixture-release-key"

        def setUp(self):
            temporary = tempfile.TemporaryDirectory()
            self.addCleanup(temporary.cleanup)
            self.directory = Path(temporary.name)
            self.archives = [f"kiana-{self.version}-{group[0]}" for group in PLATFORMS]
            self.optional = [name.replace("kiana-", "kiana-codex-", 1) for name in self.archives]
            self.vsix = "kiana-vscode-1.0.0.vsix"
            self.cloud = cloud_asset(self.version)
            for name in self.archives + self.optional:
                self.write_archive(name)
            self.symbols = symbol_assets(self.version)
            for platform in SYMBOL_PLATFORMS:
                self.write_symbol_archive(platform)
            self.write_cloud_archive(self.cloud)
            for name in SBOMS:
                (self.directory / name).write_text(
                    '{"bomFormat":"CycloneDX","components":[{"name":"fixture"}]}', encoding="utf-8"
                )
            for name in ide_packages(self.version):
                pkg = self.directory / name
                pkg.write_bytes({".deb": b"!<arch>\ndebian-binary", ".exe": b"MZ",
                                 ".dmg": b"koly" + bytes(508)}[pkg.suffix])
                (self.directory / (name + ".sha256")).write_text(f"{sha256(pkg)}  {name}\n")
            self.write_vsix()
            self.write_json(VSIX_SBOM, check_vsix(self.directory / self.vsix))
            for name in RELEASE_METADATA:
                data = "Attribution: https://opencode.ai/" if name == "NOTICE" else "Release text"
                (self.directory / name).write_text(data, encoding="utf-8")
            (self.directory / "manifest.json.sig").write_bytes(bytes(64))
            self.write_integrity_files()

        def write_json(self, name, contents):
            (self.directory / name).write_text(json.dumps(contents), encoding="utf-8")

        def write_vsix(self, *, js=b"exports.activate = () => {}", commands=("kiana.openAgent", "kiana.openWork")):
            with zipfile.ZipFile(self.directory / self.vsix, "w", zipfile.ZIP_DEFLATED) as archive:
                archive.writestr("extension.vsixmanifest", (
                    '<PackageManifest><Metadata><Identity Id="kiana-vscode" Publisher="kiana" '
                    'Version="1.0.0" /></Metadata></PackageManifest>'
                ))
                archive.writestr("[Content_Types].xml", "<Types/>")
                archive.writestr("extension/LICENSE.txt", "MIT License")
                archive.writestr("extension/readme.md", "Kiana for VS Code")
                archive.writestr("extension/extension.js", js)
                archive.writestr("extension/package.json", json.dumps({
                    "name": "kiana-vscode", "publisher": "kiana", "version": "1.0.0",
                    "main": "./extension.js",
                    "contributes": {"commands": [{"command": name} for name in commands]},
                }))

        def write_archive(self, name, extra=None, *, omit=None):
            windows = name.endswith(".zip")
            suffix = ".zip" if windows else ".tar.gz"
            package = name.removesuffix(suffix)
            codex = name.startswith("kiana-codex-")
            binary = "kiana-codex" if codex else "kiana"
            contents = {}
            if binary != omit:
                contents[f"{package}/{binary}{'.exe' if windows else ''}"] = b"binary"
            metadata = ARCHIVE_METADATA if codex else RELEASE_METADATA
            if not codex and omit != MULTICALL_MARKER:
                contents[f"{package}/{MULTICALL_MARKER}"] = MULTICALL_FORMAT
            contents.update({f"{package}/{base}": b"Release text" for base in metadata if base != omit})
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

        def write_symbol_archive(self, platform, *, build_id=None, extra=None, newline="\n", comment=b""):
            name = next(n for n in symbol_assets(self.version) if f"-{platform}.symbols." in n)
            build_id = build_id if build_id is not None else f"fixture-{platform}"
            contents = {
                "BUILD-ID": (build_id + newline).encode("ascii"),
                "platform": (platform + newline).encode("ascii"),
            }
            if platform.startswith("windows-"):
                contents["kiana.pdb"] = b"symbols"
            elif platform.startswith("macos-"):
                contents["kiana.dSYM/Contents/Resources/DWARF/kiana"] = b"symbols"
            else:
                contents["kiana.dwp"] = b"symbols"
            contents.update(extra or {})
            file = self.directory / name
            if name.endswith(".zip"):
                with zipfile.ZipFile(file, "w", compression=zipfile.ZIP_DEFLATED) as archive:
                    archive.comment = comment
                    for member, data in contents.items():
                        archive.writestr(member, data)
            else:
                with tarfile.open(file, "w:gz") as archive:
                    for member, data in contents.items():
                        entry = tarfile.TarInfo(member)
                        entry.size = len(data)
                        entry.mode = 0o644
                        archive.addfile(entry, BytesIO(data))
            return name

        def write_cloud_archive(self, name, extra=None, *, omit=()):
            top = name.removesuffix(".tar.gz")
            contents = {
                f"{top}/VERSION": b"1.0.0\n",
                f"{top}/package.json": json.dumps({
                    "name": "kiana-cloud", "private": True, "type": "module", "version": "1.0.0",
                    "scripts": {"deploy:setup": "node scripts/deploy.mjs", "doctor": "node scripts/doctor.mjs"},
                    "wranglerVersion": "4.176.0",
                }).encode(),
                f"{top}/wrangler.toml": b'name = "kiana-account"\nmain = "build/index.js"\n',
                f"{top}/README.md": b"# kiana-cloud\n",
                f"{top}/LICENSE": b"MIT License\n",
                f"{top}/NOTICE": b"Attribution https://opencode.ai/\n",
                f"{top}/build/index.js": b"export default {};\n",
                f"{top}/build/index_bg.wasm": b"\0asm",
                f"{top}/scripts/deploy.mjs": b"export {};\n",
                f"{top}/scripts/doctor.mjs": b"export {};\n",
                f"{top}/scripts/wrangler.mjs": b"export {};\n",
                f"{top}/scripts/vapid.mjs": b"export {};\n",
                f"{top}/scripts/node.mjs": b"export {};\n",
                f"{top}/scripts/model-catalog.mjs": b"export {};\n",
                f"{top}/scripts/worker-cpu.mjs": b"export {};\n",
                f"{top}/web/index.html": b"<html></html>\n",
                f"{top}/migrations/0001_init.sql": b"CREATE TABLE t (id TEXT);\n",
            }
            contents.update(extra or {})
            for key in omit:
                contents.pop(key, None)
            with tarfile.open(self.directory / name, "w:gz") as archive:
                for member, data in contents.items():
                    entry = tarfile.TarInfo(member)
                    entry.size = len(data)
                    entry.mode = 0o644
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
                "artifacts": {name: checksums[name] for name in self.archives + self.optional},
                "distribution": checksums,
            })

        def check(self):
            return check_release(self.directory)

        def test_compliant_release_and_notice(self):
            self.assertEqual(self.check(), (8, 1))

        def test_missing_symbol_archive(self):
            name = sorted(self.symbols)[0]
            (self.directory / name).unlink()
            with self.assertRaisesRegex(ValueError, r"missing release assets: kiana-.*\.symbols"):
                self.check()

        def test_symbol_archive_requires_a_valid_build_id(self):
            self.write_symbol_archive("linux-x86_64", build_id="bad id")
            self.write_integrity_files()
            with self.assertRaisesRegex(ValueError, "invalid BUILD-ID"):
                self.check()

        def test_symbol_archive_accepts_crlf_metadata(self):
            self.write_symbol_archive("windows-x86_64", newline="\r\n")
            self.write_integrity_files()
            self.assertEqual(self.check(), (8, 1))

        def test_symbol_archive_rejects_embedded_newline_in_build_id(self):
            self.write_symbol_archive("linux-x86_64", build_id="abc\nxyz")
            self.write_integrity_files()
            with self.assertRaisesRegex(ValueError, "invalid BUILD-ID"):
                self.check()

        def test_symbol_archive_requires_macos_dwarf_members(self):
            name = next(n for n in symbol_assets(self.version) if "-macos-aarch64.symbols." in n)
            contents = {
                "BUILD-ID": b"fixture-macos-aarch64\n",
                "platform": b"macos-aarch64\n",
                "kiana.dSYM/Contents/Info.plist": b"plist",
            }
            with tarfile.open(self.directory / name, "w:gz") as archive:
                for member, data in contents.items():
                    entry = tarfile.TarInfo(member)
                    entry.size = len(data)
                    entry.mode = 0o644
                    archive.addfile(entry, BytesIO(data))
            self.write_integrity_files()
            with self.assertRaisesRegex(ValueError, "missing DWARF"):
                self.check()

        def test_symbol_archive_rejects_private_build_paths(self):
            self.write_symbol_archive("linux-x86_64", extra={"kiana.dwp": b"/home/runner/work/kiana"})
            self.write_integrity_files()
            with self.assertRaisesRegex(ValueError, "private build path"):
                self.check()

        def test_symbol_archive_rejects_private_build_paths_in_names_and_comments(self):
            self.write_symbol_archive("linux-x86_64", extra={"runner/work/kiana.dwp": b"symbols"})
            self.write_integrity_files()
            with self.assertRaisesRegex(ValueError, "private build path"):
                self.check()
            self.write_symbol_archive("linux-x86_64")
            self.write_symbol_archive("windows-x86_64", comment=b"/home/runner/work/kiana")
            self.write_integrity_files()
            with self.assertRaisesRegex(ValueError, "private build path"):
                self.check()

        def test_symbol_archive_metadata_whitespace_is_strict(self):
            for build_id in (" abc", "abc\n"):
                with self.subTest(build_id=build_id):
                    self.write_symbol_archive("linux-x86_64", build_id=build_id)
                    self.write_integrity_files()
                    with self.assertRaisesRegex(ValueError, "invalid BUILD-ID"):
                        self.check()

        def test_symbol_archive_rejects_unexpected_members(self):
            self.write_symbol_archive("windows-x86_64", extra={"notes.txt": b"notes"})
            self.write_integrity_files()
            with self.assertRaisesRegex(ValueError, "unexpected symbol member"):
                self.check()

        def test_symbol_archives_require_distinct_build_ids(self):
            self.write_symbol_archive("linux-x86_64", build_id="same")
            self.write_symbol_archive("macos-aarch64", build_id="same")
            self.write_integrity_files()
            with self.assertRaisesRegex(ValueError, "distinct build identifiers"):
                self.check()

        def test_cloud_archive_is_required(self):
            (self.directory / self.cloud).unlink()
            with self.assertRaisesRegex(ValueError, "missing release assets: kiana-cloud"):
                self.check()

        def test_cloud_archive_rejects_build_section_and_dependency_dirs(self):
            top = self.cloud.removesuffix(".tar.gz")
            self.write_cloud_archive(self.cloud, {
                f"{top}/wrangler.toml": b'name = "x"\n[build]\ncommand = "worker-build"\nmain = "build/index.js"\n',
            })
            with self.assertRaisesRegex(ValueError, r"must not contain a \[build\] section"):
                check_cloud_archive(self.directory / self.cloud, self.version)
            for header in (b"[ build ]", b'["build"]', b"[build.upload]"):
                self.write_cloud_archive(self.cloud, {
                    f"{top}/wrangler.toml": b'name = "x"\n' + header
                    + b'\ncommand = "worker-build"\nmain = "build/index.js"\n',
                })
                with self.assertRaisesRegex(ValueError, r"must not contain a \[build\] section"):
                    check_cloud_archive(self.directory / self.cloud, self.version)
            self.write_cloud_archive(self.cloud, {f"{top}/node_modules/wrangler/index.js": b"x"})
            with self.assertRaisesRegex(ValueError, "forbidden cloud package path"):
                check_cloud_archive(self.directory / self.cloud, self.version)

        def test_cloud_archive_requires_wasm_and_pinned_wrangler(self):
            top = self.cloud.removesuffix(".tar.gz")
            self.write_cloud_archive(self.cloud, omit=[f"{top}/build/index_bg.wasm"])
            with self.assertRaisesRegex(ValueError, "missing cloud package files: build/index_bg.wasm"):
                check_cloud_archive(self.directory / self.cloud, self.version)
            self.write_cloud_archive(self.cloud, {
                f"{top}/package.json": json.dumps({
                    "name": "kiana-cloud", "private": True, "type": "module", "version": "1.0.0",
                    "scripts": {"deploy:setup": "node scripts/deploy.mjs", "doctor": "node scripts/doctor.mjs"},
                    "wranglerVersion": "9.9.9",
                }).encode(),
            })
            with self.assertRaisesRegex(ValueError, "wranglerVersion must be 4.176.0"):
                check_cloud_archive(self.directory / self.cloud, self.version)

        def test_cloud_archive_requires_model_catalog_module(self):
            top = self.cloud.removesuffix(".tar.gz")
            self.write_cloud_archive(self.cloud, omit=[f"{top}/scripts/model-catalog.mjs"])
            with self.assertRaisesRegex(
                ValueError, "missing cloud package files: scripts/model-catalog.mjs"
            ):
                check_cloud_archive(self.directory / self.cloud, self.version)

        def test_cloud_archive_requires_worker_cpu_module(self):
            top = self.cloud.removesuffix(".tar.gz")
            self.write_cloud_archive(self.cloud, omit=[f"{top}/scripts/worker-cpu.mjs"])
            with self.assertRaisesRegex(
                ValueError, r"missing cloud package files: scripts/worker-cpu\.mjs"
            ):
                check_cloud_archive(self.directory / self.cloud, self.version)

        def test_cloud_archive_rejects_other_top_level(self):
            self.write_cloud_archive(self.cloud, {"other/file": b"x"})
            with self.assertRaisesRegex(ValueError, "cloud archive must keep all files under"):
                check_cloud_archive(self.directory / self.cloud, self.version)

        def test_missing_ide_package(self):
            (self.directory / sorted(ide_packages(self.version))[0]).unlink()
            with self.assertRaisesRegex(ValueError, "missing release assets: kiana-ide"):
                self.check()

        def test_incorrect_ide_sidecar(self):
            pkg = sorted(ide_packages(self.version))[0]
            (self.directory / (pkg + ".sha256")).write_text(f"{'0' * 64}  {pkg}\n")
            self.write_integrity_files()
            with self.assertRaisesRegex(ValueError, "IDE checksum mismatch"):
                self.check()

        def test_invalid_ide_format(self):
            pkg = self.directory / sorted(ide_packages(self.version))[0]
            pkg.write_bytes(b"bad installer")
            (self.directory / (pkg.name + ".sha256")).write_text(f"{sha256(pkg)}  {pkg.name}\n")
            self.write_integrity_files()
            with self.assertRaisesRegex(ValueError, "invalid IDE installer format"):
                self.check()

        def test_missing_extension(self):
            (self.directory / self.vsix).unlink()
            with self.assertRaisesRegex(ValueError, "missing release assets: kiana-vscode"):
                self.check()

        def test_unexpected_desktop_installer(self):
            (self.directory / "kiana.msi").write_bytes(b"installer")
            with self.assertRaisesRegex(ValueError, "unexpected desktop asset"):
                self.check()

        def test_agent_and_work_must_both_be_available(self):
            self.write_vsix(commands=("kiana.openAgent",))
            self.write_integrity_files()
            with self.assertRaisesRegex(ValueError, "missing Agent or Work command"):
                self.check()

        def test_extension_payload_scan(self):
            self.write_vsix(js=b"import '@opencode/client'")
            self.write_integrity_files()
            with self.assertRaisesRegex(ValueError, "forbidden marker @opencode/"):
                self.check()

        def test_extension_identity(self):
            path = self.directory / self.vsix
            path = path.rename(self.directory / "kiana-vscode-2.0.0.vsix")
            with self.assertRaisesRegex(ValueError, "incorrect VSIX identity"):
                check_vsix(path)

        def test_reference_project_in_tar(self):
            self.write_archive(self.archives[0], {"reference_project/NOTICE": b"attribution"})
            self.write_integrity_files()
            with self.assertRaisesRegex(ValueError, "forbidden reference_project path"):
                self.check()

        def test_supported_opencode_go_endpoint_in_zip_contents(self):
            stem = self.archives[-1].removesuffix(".zip")
            self.write_archive(self.archives[-1], {f"{stem}/kiana.exe": b"https://OpenCode.ai/api"})
            self.write_integrity_files()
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

        def test_multicall_is_explicit_and_cannot_hide_a_second_binary(self):
            archive = self.archives[0]
            for missing in ("kiana", MULTICALL_MARKER):
                self.write_archive(archive, omit=missing)
                with self.assertRaisesRegex(ValueError, f"must contain exactly one {missing}"):
                    check_archive_contents(self.directory / archive)
            for binary in ("kiana-rpc", "kiana-host", "kiana-codex"):
                self.write_archive(archive, {binary: b"duplicate"})
                with self.assertRaisesRegex(ValueError, "unexpected payload files"):
                    check_archive_contents(self.directory / archive)

        def test_compressed_package_budget_precedes_extraction(self):
            archive = self.directory / self.archives[0]
            with archive.open("wb") as out:
                out.truncate(LINUX_MAX_BYTES)
            with self.assertRaisesRegex(ValueError, "package budget"):
                check_archive_contents(archive)

        def test_matching_optional_archive_required(self):
            (self.directory / self.optional[0]).unlink()
            with self.assertRaisesRegex(ValueError, "missing archive: kiana-codex"):
                self.check()

        def test_codex_client_and_metadata_required_on_all_platforms(self):
            for archive in self.optional:
                for name in ("kiana-codex", "CODEX-LICENSE", "CODEX-NOTICE", "CODEX-REVISION"):
                    with self.subTest(archive=archive, missing=name):
                        self.write_archive(archive, omit=name)
                        with self.assertRaisesRegex(ValueError, f"must contain exactly one {name}"):
                            check_archive_contents(self.directory / archive)

        def test_codex_payload_validation(self):
            archive = self.optional[0]
            prefix = archive.removesuffix(".tar.gz")
            for name, data, error in (
                ("kiana-codex", b"", "invalid kiana-codex"),
                ("CODEX-LICENSE", b" \n", "empty release metadata"),
                ("CODEX-REVISION", b"", "empty release metadata"),
                ("CODEX-NOTICE", b"sentry.io", "forbidden marker"),
                ("kiana-codex", b"compiled sentry.io", "forbidden marker"),
            ):
                with self.subTest(member=name, error=error):
                    self.write_archive(archive, {f"{prefix}/{name}": data})
                    with self.assertRaisesRegex(ValueError, error):
                        check_archive_contents(self.directory / archive)
            self.write_archive(archive, {"kiana-codex": b"binary"}, omit="kiana-codex")
            with self.assertRaisesRegex(ValueError, "together"):
                check_archive_contents(self.directory / archive)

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

        def test_vsix_sbom_digest_must_match(self):
            self.write_vsix(js=b"edited")
            self.write_integrity_files()
            with self.assertRaisesRegex(ValueError, "extension SBOM does not match"):
                self.check()

        def test_standalone_payload_scan(self):
            with tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                (root / "bundle.js").write_bytes(b"https://sentry.io")
                with self.assertRaisesRegex(ValueError, r"bundle\.js: forbidden marker sentry\.io"):
                    scan_tree(root)

    suite = unittest.defaultTestLoader.loadTestsFromTestCase(ReleaseChecks)
    return 0 if unittest.TextTestRunner(verbosity=2).run(suite).wasSuccessful() else 1


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, nargs="?", help=argparse.SUPPRESS)
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--dir", type=Path, help="check a complete release directory")
    modes.add_argument("--scan-dir", type=Path, help="scan a payload directory for forbidden markers")
    modes.add_argument("--self-test", action="store_true", help="run temporary release fixture tests")
    modes.add_argument("--vsix", type=Path, help="check a packaged VS Code extension")
    parser.add_argument("--write-vsix-sbom", action="store_true", help="write the extension SBOM beside the VSIX")
    profiles = parser.add_mutually_exclusive_group()
    profiles.add_argument("--candidate", action="store_true", help="validate an unpublished, unsigned candidate")
    profiles.add_argument("--github-only", action="store_true", help="check files, verify GitHub attestations separately")
    args = parser.parse_args()
    if (args.github_only or args.candidate) and not args.dir:
        parser.error("--candidate and --github-only require --dir")
    if args.write_vsix_sbom and args.vsix is None:
        parser.error("--write-vsix-sbom requires --vsix")
    if args.directory and (args.dir or args.scan_dir or args.self_test or args.vsix):
        parser.error("use only one check mode")
    if args.self_test:
        return self_test()
    directory = args.dir or args.directory
    if directory is None and args.scan_dir is None and args.vsix is None:
        parser.error("--dir, --scan-dir, --vsix, or --self-test is required")
    try:
        if args.vsix is not None:
            sbom = check_vsix(args.vsix)
            if args.write_vsix_sbom:
                args.vsix.with_name(VSIX_SBOM).write_text(json.dumps(sbom, indent=2) + "\n", encoding="utf-8")
            print(f"Verified VSIX {args.vsix}")
        elif args.scan_dir is not None:
            count = len(scan_tree(args.scan_dir))
            if not count:
                raise ValueError(f"{args.scan_dir}: empty payload directory")
            print(f"Scanned {count} files in {args.scan_dir}")
        elif directory is not None:
            archives, extensions = check_release(directory, candidate=args.candidate, github_only=args.github_only)
            print(f"Verified {archives} release archives and {extensions} VSIX in {directory}")
    except (ValueError, OSError, EOFError, OverflowError, RuntimeError, tarfile.TarError, zipfile.BadZipFile) as error:
        print(f"check_release_artifacts: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())

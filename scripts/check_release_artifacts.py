#!/usr/bin/env python3
"""Check a release directory and its manifest before distribution."""

import argparse
import hashlib
import json
from pathlib import Path
import re
import sys
import tarfile
import zipfile


TAG = re.compile(
    r"v?(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)"
    r"(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?"
)
SUM_LINE = re.compile(r"([0-9a-fA-F]{64})[ \t]+\*?([A-Za-z0-9._+-]+)")
PLATFORMS = (
    ("linux-x86_64.tar.gz", "linux-x64.tar.gz"),
    ("macos-aarch64.tar.gz", "darwin-arm64.tar.gz"),
    ("macos-x86_64.tar.gz", "darwin-x64.tar.gz"),
    ("windows-x86_64.zip", "windows-x64.zip"),
)
OPTIONAL_PLATFORMS = (("linux-aarch64.tar.gz", "linux-arm64.tar.gz"),)


def unique_object(pairs):
    obj = {}
    for key, value in pairs:
        if key in obj:
            raise ValueError(f"duplicate manifest key: {key}")
        obj[key] = value
    return obj


def read_checksums(path):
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


def sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as file:
        for block in iter(lambda: file.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def check_changelog(archive):
    suffix = ".zip" if archive.name.endswith(".zip") else ".tar.gz"
    package = archive.name[: -len(suffix)]
    candidates = {"CHANGELOG.md", f"{package}/CHANGELOG.md"}
    if suffix == ".zip":
        with zipfile.ZipFile(archive) as file:
            entries = file.infolist()
            changelogs = [
                entry for entry in entries
                if entry.filename.removeprefix("./") in candidates and not entry.is_dir()
            ]
            if len(changelogs) == 1 and file.read(changelogs[0]).strip():
                return
    else:
        with tarfile.open(archive, "r:gz") as file:
            changelogs = [
                entry for entry in file
                if entry.name.removeprefix("./") in candidates and entry.isfile()
            ]
            if len(changelogs) == 1:
                with file.extractfile(changelogs[0]) as changelog:
                    if changelog.read().strip():
                        return
    raise ValueError(f"{archive.name} must contain one nonempty CHANGELOG.md")


def check_release(directory):
    manifest = json.loads(
        (directory / "manifest.json").read_text(encoding="utf-8"), object_pairs_hook=unique_object
    )
    if (
        not isinstance(manifest, dict)
        or type(manifest.get("schemaVersion")) is not int
        or manifest["schemaVersion"] != 1
    ):
        raise ValueError("manifest schemaVersion must be 1")
    version = manifest.get("version")
    if not isinstance(version, str) or TAG.fullmatch(version) is None:
        raise ValueError("manifest version must be a release tag")

    archives = {
        path.name for path in directory.iterdir()
        if path.name.endswith((".tar.gz", ".zip"))
    }
    accepted = set()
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
    if not (directory / "CHANGELOG.md").read_text(encoding="utf-8").strip():
        raise ValueError("CHANGELOG.md is empty")

    checksums = read_checksums(directory / "SHA256SUMS")
    if set(checksums) != archives:
        raise ValueError("SHA256SUMS must list every release archive exactly once")
    artifacts = manifest.get("artifacts")
    if not isinstance(artifacts, dict) or not all(
        isinstance(digest, str) and re.fullmatch(r"[0-9a-fA-F]{64}", digest)
        for digest in artifacts.values()
    ):
        raise ValueError("manifest artifacts must map archive names to SHA256 digests")
    if {name: digest.lower() for name, digest in artifacts.items()} != checksums:
        raise ValueError("manifest artifacts do not match SHA256SUMS")

    for name, expected in sorted(checksums.items()):
        archive = directory / name
        if sha256(archive) != expected:
            raise ValueError(f"SHA256 mismatch for {name}")
        check_changelog(archive)
    return len(archives)


def main():
    parser = argparse.ArgumentParser(
        description=__doc__,
        epilog='manifest.json requires schemaVersion 1, a version tag, and artifacts {"filename": "sha256"}.',
    )
    parser.add_argument("directory", type=Path, help="directory containing the release assets")
    args = parser.parse_args()
    try:
        count = check_release(args.directory)
    except (ValueError, OSError, EOFError, tarfile.TarError, zipfile.BadZipFile) as error:
        print(f"check_release_artifacts: {error}", file=sys.stderr)
        return 1
    print(f"Verified {count} release archives in {args.directory}")
    return 0


if __name__ == "__main__":
    sys.exit(main())

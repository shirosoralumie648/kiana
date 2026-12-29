#!/usr/bin/env python3
"""Build Kiana release assets from a versioned checkout. No network or GitHub token required."""

from __future__ import annotations

import argparse
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
from urllib.parse import unquote
import zipfile

from check_architecture import guide_anchors, guide_links
import check_release_artifacts as artifacts

PLATFORMS = {
    "linux-x86_64": "tar.gz",
    "macos-aarch64": "tar.gz",
    "macos-x86_64": "tar.gz",
    "windows-x86_64": "zip",
}
KEY_ID = re.compile(r"[A-Za-z0-9._-]{1,128}")
PUBLIC_KEY = re.compile("[0-9a-fA-F]{64}")


def require(ok: bool, message: str) -> None:
    if not ok:
        raise ValueError(message)


def version(tag: str) -> str:
    # Never interpolate an unchecked ref in a shell command or a filesystem path.
    require(tag.startswith("v") and "+" not in tag and bool(artifacts.TAG.fullmatch(tag)),
            "Expected vMAJOR.MINOR.PATCH or a v-prefixed prerelease")
    base, _, suffix = tag[1:].partition("-")
    for part in suffix.split("."):
        require(not (part.isdecimal() and len(part) > 1 and part.startswith("0")),
                "Invalid numeric prerelease identifier")
    return base


def changelog(tag: str, source: str) -> str:
    """Select one H2 section. A heading in a fenced example is not a release."""
    sections = []
    fence = ""
    lines = source.splitlines()
    for i, line in enumerate(lines):
        if fence:
            if re.fullmatch(r" {0,3}" + fence[0] + "{" + str(len(fence)) + r",}\s*", line):
                fence = ""
        elif match := re.match(r" {0,3}(`{3,}|~{3,})", line):
            fence = match[1]
        elif line.startswith("## "):
            sections.append(i)
    heading = re.compile(r"## \[v?" + re.escape(tag[1:]) + r"\](?:\s+-\s+.+)?")
    matches = [n for n, i in enumerate(sections) if heading.fullmatch(lines[i])]
    require(len(matches) == 1, f"CHANGELOG.md needs exactly one section for {tag}")
    n = matches[0]
    start = sections[n]
    stop = (sections + [len(lines)])[n + 1]
    body = "\n".join(line for line in lines[start + 1:stop] if not re.match(r"^\[[^\]]+\]:", line)).strip()
    require(bool(body), f"Empty release notes for {tag}")
    return f"{lines[start]}\n\n{body}\n"


def check_package_guides(root: Path, repository: str, tag: str) -> None:
    """The VSIX and SDK readers see these links outside a Git checkout."""
    wiki = (root / "docs/wiki").resolve()
    prefix = f"{repository}/blob/{tag}/docs/wiki/"
    for name in ("desktop/README.md", "sdks/python/README.md", "sdks/typescript/README.md"):
        found = False
        for number, link in guide_links(root / name):
            if not (link.startswith(repository + "/blob/") and "/docs/wiki/" in link):
                continue
            location = f"{name}:{number}"
            require(link.startswith(prefix), f"{location}: link the Wiki for {tag}, got {link}")
            url, _, fragment = link[len(prefix):].partition("#")
            page = (wiki / unquote(url.partition("?")[0])).resolve()
            require(page.is_relative_to(wiki) and page.is_file() and page.suffix == ".md",
                    f"{location}: missing Wiki page {link}")
            require(not fragment or unquote(fragment) in guide_anchors(page),
                    f"{location}: missing Wiki heading {link}")
            found = True
        require(found, f"{name}: expected a packaged guide link under {prefix}")


def metadata(root: Path, tag: str) -> tuple[str, str]:
    try:
        import tomllib
    except ImportError:
        raise ValueError("Version checking requires Python 3.11 or newer") from None
    base = version(tag)

    def toml(name: str) -> dict:
        return tomllib.loads((root / name).read_text(encoding="utf-8"))

    def check(name: str, value: str) -> None:
        require(value == base, f"{name} version must be {base}, got {value!r}")

    workspace = toml("Cargo.toml")["workspace"]
    check("Cargo.toml", workspace["package"]["version"])
    locked = {(p["name"], p["version"]) for p in toml("Cargo.lock")["package"] if "source" not in p}
    for member in workspace["members"]:
        package = toml(f"{member}/Cargo.toml")["package"]
        name = package["name"]
        if package["version"] != {"workspace": True}:
            check(name, package["version"])
        require((name, base) in locked, f"Cargo.lock does not contain {name} {base}")
    check("sdks/python/pyproject.toml", toml("sdks/python/pyproject.toml")["project"]["version"])
    check("ide/native/Cargo.toml", toml("ide/native/Cargo.toml")["package"]["version"])
    for name in ("desktop/package.json", "ide/package.json", "ide/package-lock.json",
                 "ide/extension/package.json", "sdks/typescript/package.json", "sdks/typescript/package-lock.json"):
        data = artifacts.read_json(root / name)
        check(name, data.get("version"))
        if name.endswith("-lock.json"):
            check(name + " packages root", data["packages"][""].get("version"))
    pin = (root / "third_party/codex/REVISION").read_text(encoding="ascii").strip()
    require(bool(re.fullmatch("[0-9a-f]{40}", pin)), "Expected a pinned 40-digit compatibility client revision")
    notes = changelog(tag, (root / "CHANGELOG.md").read_text(encoding="utf-8"))
    # Standalone installs must carry their own copy even outside the source tree.
    license_text = (root / "LICENSE").read_text(encoding="utf-8")
    for name in ("desktop/LICENSE", "sdks/python/LICENSE", "sdks/typescript/LICENSE"):
        require((root / name).read_text(encoding="utf-8") == license_text, f"{name} differs from LICENSE")
    check_package_guides(root, workspace["package"]["repository"], tag)
    return pin, notes


def next_version(current: str, step: str) -> str:
    major, minor, patch = map(int, current.split("."))
    return {"patch": f"{major}.{minor}.{patch + 1}", "minor": f"{major}.{minor + 1}.0",
            "major": f"{major + 1}.0.0"}[step]


def bump(root: Path, step: str, today: str) -> str:
    """Move every package, lockfile, packaged guide and the unreleased notes to the next version."""
    source = (root / "Cargo.toml").read_text(encoding="utf-8")
    found = re.findall(r'(?m)^version = "([0-9]+\.[0-9]+\.[0-9]+)"$', source)
    require(len(found) == 1, "Cargo.toml needs exactly one workspace version")
    old, new = found[0], next_version(found[0], step)
    changed: dict[str, str] = {}

    def edit(name: str, pattern: str, replacement: str, count: int = 0) -> None:
        text = (root / name).read_text(encoding="utf-8")
        text, seen = re.subn(pattern, replacement, text, count=count, flags=re.M)
        require(bool(seen), f"{name}: found no version {old}")
        changed[name] = text

    dotted = re.escape(old)
    for name in ("Cargo.toml", "ide/native/Cargo.toml", "sdks/python/pyproject.toml"):
        edit(name, rf'^version = "{dotted}"$', f'version = "{new}"')
    # Path dependencies carry no source line. kiana-cloud is deployed, not released, and keeps its own version.
    for name in ("Cargo.lock", "cloud/Cargo.lock", "ide/native/Cargo.lock"):
        edit(name, rf'^(name = "kiana-(?!cloud")[^"]+"\nversion = )"{dotted}"$(?!\nsource)', rf'\g<1>"{new}"')
    for name in ("desktop/package.json", "ide/package.json", "ide/extension/package.json", "sdks/typescript/package.json"):
        edit(name, rf'"version": "{dotted}"', f'"version": "{new}"', 1)
    for name in ("ide/package-lock.json", "sdks/typescript/package-lock.json"):
        edit(name, rf'"version": "{dotted}"', f'"version": "{new}"', 2)
    for name in ("desktop/README.md", "sdks/python/README.md", "sdks/typescript/README.md"):
        edit(name, rf"(?<![\d.]){dotted}(?![\d.]*\d)", new)

    notes = (root / "CHANGELOG.md").read_text(encoding="utf-8")
    body = re.search(r"^## \[Unreleased\]\n(.*?)(?=^## \[)", notes, re.M | re.S)
    if body is None or not body[1].strip():
        raise ValueError("CHANGELOG.md: write what changed under [Unreleased] first")
    notes = notes[:body.start(1)] + f"\n## [{new}] - {today}\n" + notes[body.start(1):]
    link = re.search(rf"^\[{dotted}\]: (\S+/)v{dotted}$", notes, re.M)
    if link is None:
        raise ValueError(f"CHANGELOG.md: missing the link for {old}")
    changed["CHANGELOG.md"] = notes[:link.start()] + f"[{new}]: {link[1]}v{new}\n" + notes[link.start():]
    for name, text in changed.items():
        with open(root / name, "w", encoding="utf-8", newline="\n") as file:
            file.write(text)
    metadata(root, "v" + new)
    return new


def signing_keys() -> tuple[str, str]:
    """An explicit signing policy avoids silently downgrading a configured release."""
    key_id = os.environ.get("KEY_ID", "")
    public = os.environ.get("PUBLIC_KEY", "")
    policy = os.environ.get("SIGNING_POLICY", "ed25519")
    if policy == "github":
        require(not key_id and not public, "Configured Ed25519 keys require the ed25519 signing policy")
    else:
        require(policy == "ed25519" and bool(KEY_ID.fullmatch(key_id)) and bool(PUBLIC_KEY.fullmatch(public)),
                "Ed25519 releases require a key ID and a 32-byte hex public key")
    return key_id, public.lower()


def prepare(tag: str, root: Path, staging: Path) -> None:
    pin, notes = metadata(root, tag)
    key_id, public = signing_keys()
    staging.mkdir()
    (staging / "CHANGELOG.md").write_text(notes, encoding="utf-8")
    for name in ("LICENSE", "NOTICE"):
        shutil.copyfile(root / name, staging / name)
    if output := os.environ.get("GITHUB_OUTPUT"):
        with open(output, "a", encoding="utf-8") as f:
            print(f"tag={tag}", f"prerelease={str('-' in tag).lower()}", f"codex_revision={pin}",
                  f"update_keys={key_id + '=' + public if key_id else ''}", sep="\n", file=f)


def archive_name(tag: str, platform: str, *, codex: bool = False) -> str:
    product = "kiana-codex" if codex else "kiana"
    return f"{product}-{tag}-{platform}.{PLATFORMS[platform]}"


def platform_assets(tag: str) -> set[str]:
    return {archive_name(tag, platform, codex=client)
            for platform in PLATFORMS for client in (False, True)}


def symbol_asset_name(tag: str, platform: str) -> str:
    return f"kiana-{tag}-{platform}.symbols.{PLATFORMS[platform]}"


def symbol_assets(tag: str) -> set[str]:
    return {symbol_asset_name(tag, platform) for platform in PLATFORMS}


def symbols(tag: str, platform: str, build_id: str, debug: Path, dist: Path) -> Path:
    version(tag)
    require(platform in PLATFORMS, f"Unknown platform {platform}")
    require(bool(artifacts.BUILD_ID.fullmatch(build_id)), "Expected a safe build identifier")
    require(debug.exists(), f"Missing debug input for {platform}")
    archive = dist / symbol_asset_name(tag, platform)
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)
        (root / "BUILD-ID").write_bytes((build_id + "\n").encode("ascii"))
        (root / "platform").write_bytes((platform + "\n").encode("ascii"))
        if platform.startswith("macos-"):
            require(debug.is_dir() and not debug.is_symlink() and debug.name.endswith(".dSYM"),
                    "Expected a kiana.dSYM directory")
            shutil.copytree(debug, root / "kiana.dSYM")
        elif platform.startswith("windows-"):
            require(debug.is_file() and not debug.is_symlink() and debug.suffix == ".pdb",
                    "Expected a kiana.pdb file")
            shutil.copyfile(debug, root / "kiana.pdb")
        else:
            require(debug.is_file() and not debug.is_symlink() and debug.suffix in (".debug", ".dwp"),
                    "Expected a kiana.debug or kiana.dwp file")
            shutil.copyfile(debug, root / debug.name)
        dist.mkdir(parents=True, exist_ok=True)
        files = sorted(path for path in root.rglob("*") if path.is_file())
        if platform.startswith("windows-"):
            with zipfile.ZipFile(archive, "x", compression=zipfile.ZIP_DEFLATED) as bundle:
                for path in files:
                    bundle.write(path, path.relative_to(root).as_posix())
        else:
            with tarfile.open(archive, "x:gz") as bundle:
                for path in files:
                    info = bundle.gettarinfo(path, path.relative_to(root).as_posix())
                    info.uname = ""
                    info.gname = ""
                    info.uid = 0
                    info.gid = 0
                    with path.open("rb") as handle:
                        bundle.addfile(info, handle)
    artifacts.check_symbol_archive(archive, version=tag, build_id=build_id)
    print(f"{archive.name}: {archive.stat().st_size:,} bytes")
    return archive


def cloud_asset(tag: str) -> str:
    return f"kiana-cloud-{version(tag)}.tar.gz"


def package(tag: str, platform: str, binaries: Path, notes: Path, dist: Path) -> Path:
    version(tag)
    suffix = ".exe" if platform.startswith("windows-") else ""
    common = {name: notes / name for name in artifacts.RELEASE_METADATA}
    client = {name: binaries / name for name in artifacts.CODEX_METADATA}
    main = {**common, "kiana" + suffix: binaries / ("kiana" + suffix)}
    client["kiana-codex" + suffix] = binaries / ("kiana-codex" + suffix)
    for name, path in {**main, **client}.items():
        require(path.is_file() and not path.is_symlink(), f"Missing or unsafe input for {name}")
    dist.mkdir(parents=True, exist_ok=True)
    # A marker lets the installer tell a damaged legacy archive from an
    # intentionally single-executable release without parsing version numbers.
    with tempfile.TemporaryDirectory() as temp:
        marker = Path(temp) / artifacts.MULTICALL_MARKER
        marker.write_bytes(artifacts.MULTICALL_FORMAT)
        main[marker.name] = marker
        for codex, files in ((False, main), (True, {**common, **client})):
            archive = dist / archive_name(tag, platform, codex=codex)
            stem = archive.name.removesuffix("." + PLATFORMS[platform])
            # Never glob the build directory. It may contain signing material.
            if suffix:
                with zipfile.ZipFile(archive, "x", compression=zipfile.ZIP_DEFLATED) as bundle:
                    for name, path in sorted(files.items()):
                        bundle.write(path, f"{stem}/{name}")
            else:
                with tarfile.open(archive, "x:gz") as bundle:
                    for name, path in sorted(files.items()):
                        bundle.add(path, f"{stem}/{name}", recursive=False)
            artifacts.check_archive_contents(archive)
            print(f"{archive.name}: {archive.stat().st_size:,} bytes")
    return dist / archive_name(tag, platform)


def release_files(tag: str) -> set[str]:
    return (platform_assets(tag) | symbol_assets(tag) | artifacts.ide_assets(tag)
            | artifacts.RELEASE_METADATA | set(artifacts.SBOMS)
            | {f"kiana-vscode-{version(tag)}.vsix", "install.sh", "install.ps1", cloud_asset(tag)})


def expected_manifest(tag: str, sha: str, dist: Path) -> dict:
    require(bool(re.fullmatch("[0-9a-f]{40}", sha)), "Expected the full release commit SHA")
    key_id, _ = signing_keys()
    names = release_files(tag)
    actual = {file.name for file in dist.iterdir()} - artifacts.CHECKSUM_EXCLUSIONS
    require(actual == names, "Unexpected or missing release files: " + ", ".join(sorted(names ^ actual)))
    digests = {}
    for name in sorted(names):
        path = dist / name
        require(path.is_file() and not path.is_symlink(), f"Expected a regular file for {name}")
        digests[name] = artifacts.sha256(path)
    return {
        "schemaVersion": 1,
        "version": tag,
        "commit": sha,
        "keyId": key_id or None,
        "verification": "github+ed25519" if key_id else "github",
        "artifacts": {name: digests[name] for name in sorted(platform_assets(tag))},
        "distribution": digests,
        "compatibility": {"protocol_schema": 3, "ide_daemon_api": "v1", "headless_protocol": "1.x"},
    }


def seal(tag: str, sha: str, dist: Path) -> None:
    """Freeze the exact files before passing the candidate to a more privileged job."""
    manifest = expected_manifest(tag, sha, dist)
    require(not any((dist / n).exists() for n in artifacts.CHECKSUM_EXCLUSIONS), "Already sealed")
    checksums = "".join(f"{value}  {name}\n" for name, value in manifest["distribution"].items())
    (dist / "SHA256SUMS").write_text(checksums, encoding="ascii")
    (dist / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")


def signature(dist: Path, public: str, private: str | None) -> None:
    """Verify the downloaded bytes, without reserializing the manifest."""
    payload = dist / "manifest.json"
    sig = dist / "manifest.json.sig"
    with tempfile.TemporaryDirectory() as directory:
        if private is not None:
            require(bool(private), "Missing Ed25519 private key")
            key = Path(directory) / "private.pem"
            key.touch(mode=0o600)
            key.write_text(private, encoding="ascii")
            subprocess.run(["openssl", "pkeyutl", "-sign", "-rawin", "-inkey", key, "-in", payload,
                            "-out", sig], check=True)
        der = Path(directory) / "public.der"
        der.write_bytes(bytes.fromhex("302a300506032b6570032100" + public))
        subprocess.run(["openssl", "pkeyutl", "-verify", "-rawin", "-pubin", "-keyform", "DER",
                        "-inkey", der, "-in", payload, "-sigfile", sig], check=True)


def verify(tag: str, sha: str, dist: Path, *, sign: bool = False) -> None:
    # Never pass the private key to child processes or sign an unchecked manifest.
    private = os.environ.pop("PRIVATE_KEY", "")
    key_id, public = signing_keys()
    require(not private or bool(sign and key_id), "Unexpected private key for this operation or signing policy")
    require(artifacts.read_json(dist / "manifest.json") == expected_manifest(tag, sha, dist),
            "Release manifest does not match the expected tag, commit, signing policy or assets")
    if sign:
        artifacts.check_release(dist, candidate=True)
    if key_id:
        signature(dist, public, private if sign else None)
    artifacts.check_release(dist, github_only=not key_id)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(required=True, dest="operation")
    for name in ("check", "prepare", "package", "symbols", "seal", "sign", "verify"):
        cmd = sub.add_parser(name)
        cmd.add_argument("--tag", required=True)
        if name == "prepare":
            cmd.add_argument("--output", type=Path, default=Path("release-notes"))
        elif name == "package":
            cmd.add_argument("--platform", choices=PLATFORMS, required=True)
            cmd.add_argument("--binaries", type=Path, required=True)
            cmd.add_argument("--notes", type=Path, default=Path("release-notes"))
        elif name == "symbols":
            cmd.add_argument("--platform", choices=PLATFORMS, required=True)
            cmd.add_argument("--build-id", required=True)
            cmd.add_argument("--debug", type=Path, required=True)
        elif name != "check":
            cmd.add_argument("--commit", required=True)
        if name not in ("check", "prepare"):
            cmd.add_argument("--dist", type=Path, default=Path("dist"))
    cmd = sub.add_parser("bump", help="start the next version: minor for a feature, patch for fixes only")
    cmd.add_argument("step", choices=("patch", "minor", "major"))
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[1]
    if args.operation == "bump":
        new = bump(root, args.step, datetime.now(timezone.utc).date().isoformat())
        print(f"Every version is now {new}. Read the new section of CHANGELOG.md before committing.")
        print("A major version is never released automatically. Ask the user first." if args.step == "major"
              else f"v{new} is released automatically once this reaches dev and every check is green.")
    elif args.operation == "check":
        pin, _ = metadata(root, args.tag)
        print(f"Verified {args.tag}, workspace and SDK versions, release notes and compatibility pin {pin}")
    elif args.operation == "prepare":
        prepare(args.tag, root, args.output)
    elif args.operation == "package":
        print(package(args.tag, args.platform, args.binaries, args.notes, args.dist))
    elif args.operation == "symbols":
        print(symbols(args.tag, args.platform, args.build_id, args.debug, args.dist))
    elif args.operation == "seal":
        seal(args.tag, args.commit, args.dist)
    else:
        verify(args.tag, args.commit, args.dist, sign=args.operation == "sign")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, KeyError, subprocess.CalledProcessError) as error:
        sys.exit(f"release: {error}")

#!/usr/bin/env python3
"""Verify the pinned upstream workspace and stage its native Codex client beside Kiana."""

import argparse
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[1]
VENDOR = ROOT / "third_party/codex"
TUI = Path("codex-rs/tui")
FEEDBACK = Path("codex-rs/feedback/src/lib.rs")
BINARY = "codex.exe" if os.name == "nt" else "codex"


def verify_source(source: Path, vendor: Path = VENDOR):
    revision = (vendor / "REVISION").read_text(encoding="ascii").strip()
    if not re.fullmatch("[0-9a-f]{40}", revision):
        raise ValueError("Invalid pinned Codex revision")
    for filename in ("codex-rs/Cargo.lock", "codex-rs/Cargo.toml", "codex-rs/cli/Cargo.toml",
                     "codex-rs/rust-toolchain.toml", "codex-rs/tui/Cargo.toml", FEEDBACK):
        if not (source / filename).is_file():
            raise ValueError(f"Expected a complete openai/codex checkout at {revision}, missing {source / filename}")
    head = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=source, text=True).strip()
    if head != revision:
        raise ValueError(f"Expected Codex {revision}, found {head}")
    if subprocess.check_output(["git", "status", "--porcelain"], cwd=source):
        raise ValueError("Use a clean Codex checkout at the pinned revision")
    files = subprocess.check_output(["git", "ls-files", "-z", TUI.as_posix()], cwd=source).decode().split("\0")
    expected = {Path(name) for name in files if name}
    bundled = {path.relative_to(vendor) for path in (vendor / TUI).rglob("*") if path.is_file()}
    if not expected or expected != bundled:
        raise ValueError("The vendored TUI file list differs from the pinned checkout")
    for name in sorted(expected | {Path("LICENSE"), Path("NOTICE")}):
        if (source / name).read_bytes() != (vendor / name).read_bytes():
            raise ValueError(f"Pinned Codex file differs: {name}")
    print(f"Verified Codex {revision} with {len(expected)} TUI files")


def verify_client(binary):
    help_text = subprocess.check_output([binary, "--help"], text=True, encoding="utf-8", timeout=30)
    for flag in ("--remote", "--remote-auth-token-env", "--no-alt-screen"):
        if flag not in help_text.split():
            raise ValueError(f"{binary} lacks {flag}")
    print(f"Verified Kiana transport flags for {binary}")


def stage_source(source: Path, destination: Path) -> Path:
    """Build only tracked files, without writing to the verified checkout."""
    subprocess.run(
        ["git", "checkout-index", "--all", f"--prefix={destination.as_posix()}/"],
        cwd=source, check=True,
    )
    # The pinned feedback crate parses this endpoint before either upload path.
    # Leave the TUI intact and disable upstream uploads in the build copy.
    feedback = destination / FEEDBACK
    contents, count = re.subn(
        rb'const SENTRY_DSN: &str =\s*"https://[^"\r\n]+\.sentry\.io/\d+";',
        b'// Kiana disables upstream feedback uploads.\nconst SENTRY_DSN: &str = "";',
        feedback.read_bytes(),
    )
    if count != 1:
        raise ValueError("Unexpected Codex feedback configuration, review the pinned revision")
    feedback.write_bytes(contents)
    return destination / "codex-rs"


def build(source, target, output, *, triple=None, cargo_config=None):
    command = ["cargo", "build", "--release", "--locked", "-p", "codex-cli", "--bin", "codex",
               "--target-dir", target]
    if cargo_config:
        command.extend(["--config", cargo_config.resolve()])
    if triple:
        command.extend(["--target", triple])
    with TemporaryDirectory() as temporary:
        workspace = stage_source(source, Path(temporary))
        subprocess.check_call(command, cwd=workspace)
    output.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=output) as temporary:
        stage = Path(temporary)
        executable = stage / ("kiana-" + BINARY)
        shutil.copy2(target / (triple or "") / "release" / BINARY, executable)
        verify_client(executable)
        for name in ("LICENSE", "NOTICE", "REVISION"):
            shutil.copyfile(VENDOR / name, stage / ("CODEX-" + name))
        for artifact in ("CODEX-LICENSE", "CODEX-NOTICE", "CODEX-REVISION", executable.name):
            (stage / artifact).replace(output / artifact)
    print(f"Staged {output / executable.name} and upstream license files")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, default=ROOT / "reference_project/codex")
    parser.add_argument("--target", help="native release target triple")
    parser.add_argument("--cargo-config", type=Path, help="additional Cargo config for source replacement")
    parser.add_argument("--target-dir", type=Path, default=ROOT / "target/codex-ui")
    parser.add_argument("--output", type=Path, default=ROOT / "target/release")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check-source", action="store_true", help="verify source files without building")
    mode.add_argument("--check-client", metavar="PROGRAM", help="test only the CLI flags of an installed client")
    args = parser.parse_args()
    try:
        if args.check_client:
            verify_client(args.check_client)
        else:
            source = args.source.resolve()
            verify_source(source)
            if not args.check_source:
                build(source, args.target_dir.resolve(), args.output.resolve(),
                      triple=args.target, cargo_config=args.cargo_config)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"build_codex_ui: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())

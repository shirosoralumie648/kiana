#!/usr/bin/env python3
"""Check that Tauri stays outside the root Cargo workspace."""

import argparse
import json
import re
import subprocess
from pathlib import Path

from check_no_approve_in_shell import FINISH, sources

ROOT = Path(__file__).resolve().parents[1]
TAURI = re.compile(r"(?<![a-z0-9])tauri(?![a-z0-9])", re.I)


def check(root, metadata=False):
    errors = []
    for filename in ("Cargo.toml", "Cargo.lock"):
        source = (root / filename).read_text(encoding="utf-8")
        # Strip comments while preserving quoted values on Python 3.10.
        source = re.sub(r'"(?:[^"\\]|\\.)*"|\'[^\'\n]*\'|#[^\n]*',
                        lambda match: "" if match[0].startswith("#") else match[0], source)
        if filename == "Cargo.toml":
            manifest = source
        else:
            matches = re.finditer(r"""^\s*name\s*=\s*(['"])(.*?)\1""", source, re.M)
            source = "\n".join(match[2] for match in matches)
        if TAURI.search(source):
            errors.append(f"{filename}: root Tauri reference")
    desktop = root / "desktop"
    if desktop.is_dir():
        # Only accept an exclusion in the actual workspace table.
        tables = re.split(r"^\s*\[(?:\[)?[^\]\n]+\]\]?\s*$", manifest, flags=re.M)
        headers = [h.strip() for h in re.findall(r"^\s*\[(?:\[)?([^\]\n]+)\]\]?\s*$", manifest, re.M)]
        workspace = dict(zip(headers, tables[1:])).get("workspace", "")
        excludes = re.search(r"^\s*exclude\s*=\s*\[([^\]]*)\]", workspace, re.M)
        if not excludes or not re.search(r"""(?:^|,)\s*(['"])desktop\1\s*(?:,|$)""", excludes[1]):
            errors.append("Cargo.toml: workspace.exclude must contain desktop")
        for path in sorted(sources(desktop)):
            if FINISH.search(path.read_text(encoding="utf-8")):
                errors.append(f"{path.relative_to(root)}: forbidden verification completion reference")
    if metadata:
        result = subprocess.run(
            ["cargo", "metadata", "--locked", "--offline", "--filter-platform",
             "x86_64-unknown-linux-gnu", "--format-version", "1"],
            cwd=root, text=True, capture_output=True, check=True,
        )
        if any(TAURI.search(package["name"]) for package in json.loads(result.stdout)["packages"]):
            errors.append("cargo metadata: root Tauri dependency")
    return errors


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    parser.add_argument("--check-metadata", action="store_true")
    args = parser.parse_args(argv)
    try:
        errors = check(args.root, args.check_metadata)
    except subprocess.CalledProcessError as error:
        errors = [f"cargo metadata failed: {error.stderr.strip()}"]
    except (OSError, ValueError, KeyError) as error:
        errors = [str(error)]
    print("\n".join(errors) if errors else "OK: desktop remains isolated")
    return int(bool(errors))


if __name__ == "__main__":
    raise SystemExit(main())

#!/usr/bin/env python3
"""Reject approval shortcuts in shell wrappers and desktop command sources."""

import argparse
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SHORTCUT = re.compile(r"--(?:auto[-_]approve|bypass[-_]approvals?|dangerously-skip-permissions)\b|\ballow_once\b", re.I)
FINISH = re.compile(r"\bfinish_work_verification\b|\bfinishWorkVerification\b")
TEXT_SUFFIXES = {
    ".sh", ".bash", ".zsh", ".fish", ".ps1", ".bat", ".cmd", ".rs", ".json", ".toml",
    ".js", ".mjs", ".cjs", ".ts", ".tsx", ".jsx", ".vue", ".svelte", ".html", ".yml", ".yaml", ".py", ".md", ".txt", ".lock",
}
GENERATED = {".git", "target", "node_modules", "dist"}


def sources(directory):
    for path in directory.rglob("*"):
        if GENERATED.intersection(path.relative_to(directory).parts) or not path.is_file():
            continue
        if path.suffix in TEXT_SUFFIXES:
            yield path
        elif not path.suffix:
            with path.open("rb") as stream:
                script = stream.read(2) == b"#!"
            if script:
                yield path


def check(root):
    shell = set(root.glob("scripts/*.sh")) | set(root.glob("protocol/tests/e2e/*.sh"))
    desktop = set(sources(root / "desktop/src-tauri")) | set(sources(root / "desktop/scripts"))
    errors = []
    for path in sorted(shell | desktop):
        source = path.read_text(encoding="utf-8").replace("\\\n", "")
        for number, line in enumerate(source.splitlines(), 1):
            match = SHORTCUT.search(line) or (path in desktop and FINISH.search(line))
            if match:
                errors.append(f"{path.relative_to(root)}:{number}: forbidden approval pattern {match[0]}")
    return errors


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    try:
        errors = check(parser.parse_args(argv).root)
    except (OSError, ValueError) as error:
        errors = [str(error)]
    print("\n".join(errors) if errors else "OK: no forbidden approval patterns")
    return int(bool(errors))


if __name__ == "__main__":
    raise SystemExit(main())

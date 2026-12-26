"""Content fingerprints for local Harbor tasks and the Kiana adapter."""

from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import stat


def file_sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def task_sha256(root: Path) -> str:
    if not root.is_dir():
        raise ValueError(f"missing Harbor task directory: {root}")
    digest = hashlib.sha256()

    def visit(path: Path, ancestors: set[tuple[int, int]]) -> None:
        info = path.stat()
        name = path.relative_to(root).as_posix()
        link = os.readlink(path) if path.is_symlink() else None
        executable = info.st_mode & 0o111
        if stat.S_ISREG(info.st_mode):
            record = [name, link, "file", executable, file_sha256(path)]
        elif stat.S_ISDIR(info.st_mode):
            record = [name, link, "directory", executable]
        else:
            raise ValueError(f"unsupported file in Harbor task: {path}")
        # ASCII JSON escapes arbitrary POSIX filename bytes via surrogateescape.
        digest.update(json.dumps(record, ensure_ascii=True, separators=(",", ":")).encode("ascii") + b"\n")
        if stat.S_ISDIR(info.st_mode):
            key = (info.st_dev, info.st_ino)
            if key in ancestors:
                raise ValueError(f"directory link cycle in Harbor task: {path}")
            for child in sorted(path.iterdir(), key=lambda p: os.fsencode(p.name)):
                visit(child, ancestors | {key})

    visit(root, set())
    return digest.hexdigest()


def snapshot_inputs(dataset: Path, tasks: list[str], adapter_dir: Path, binary: Path | None) -> dict:
    task_digests = {}
    for name in sorted(tasks):
        if not name or name in (".", "..") or Path(name).name != name:
            raise ValueError(f"expected a task directory name, got {name!r}")
        task_digests[name] = task_sha256(dataset / name)

    return {
        "task_tree_sha256": task_digests,
        "adapter_sha256": {
            name: file_sha256(adapter_dir / name) for name in ("kiana_agent.py", "kiana_atif.py", "host-gateway.yaml")
        },
        "kiana_binary_sha256": file_sha256(binary) if binary is not None and binary.exists() else None,
    }

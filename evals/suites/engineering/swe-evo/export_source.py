"""Export the public base revision of an engineering task, with no subsequent Git history."""

import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import tempfile


def export_source(task_file, output):
    task = json.loads(task_file.read_text())
    repo, sha = task["repo"], task["base_commit"]
    if not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repo) or not re.fullmatch(r"[0-9a-f]{40}", sha):
        raise ValueError("expected a GitHub repository and full base commit")
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output.parent) as temporary:
        cache = Path(temporary) / "upstream.git"
        subprocess.run(["git", "init", "-q", "--bare", cache], check=True)
        subprocess.run(["git", "-C", cache, "fetch", "--quiet", "--depth=1", "--no-tags",
                        f"https://github.com/{repo}.git", sha], check=True)
        actual = subprocess.check_output(["git", "-C", cache, "rev-parse", "FETCH_HEAD"], text=True).strip()
        if actual != sha:
            raise ValueError("source revision mismatch")
        staged = Path(temporary) / "snapshot.tar"
        subprocess.run(["git", "-C", cache, "archive", "--format=tar", "-o", staged, sha], check=True)
        with staged.open("rb") as source:
            digest = hashlib.sha256()
            for chunk in iter(lambda: source.read(1024 * 1024), b""):
                digest.update(chunk)
        output.hardlink_to(staged)
    return digest.hexdigest()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("task", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    print(export_source(args.task, args.output), args.output.name)

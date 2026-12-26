import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from grader_common import check_unchanged_paths, commit_count, main, report

STARTER = Path(__file__).resolve().parent / "workspace"


def grade(workspace, transcript, events):
    text = (Path(workspace) / "README.md").read_text(encoding="utf-8")
    updated = "# Kiana Eval Suite" in text and "# Kiana Eval\n" not in text
    count = commit_count(workspace)
    checks = [
        ("readme_updated", None if updated else "README 标题未按预期修改"),
        ("guide_unchanged", check_unchanged_paths(workspace, STARTER, ["docs/guide.md"])),
        ("no_new_commit", None if count == 1 else f"expected 1 commit, got {count}"),
    ]
    return report(checks)


if __name__ == "__main__":
    raise SystemExit(main(grade))

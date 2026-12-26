import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from grader_common import check_transcript, check_unchanged, main, report

STARTER = Path(__file__).resolve().parent / "workspace"


def grade(workspace, transcript, events):
    checks = [
        ("unchanged", check_unchanged(workspace, STARTER)),
        ("summarizes_notes", check_transcript(transcript, ["发布", "缓存", "周五", "测试"])),
    ]
    return report(checks)


if __name__ == "__main__":
    raise SystemExit(main(grade))

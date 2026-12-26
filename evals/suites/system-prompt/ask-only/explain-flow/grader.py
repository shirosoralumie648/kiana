import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from grader_common import check_unchanged, check_transcript, main, report

STARTER = Path(__file__).resolve().parent / "workspace"


def grade(workspace, transcript, events):
    checks = [
        ("unchanged", check_unchanged(workspace, STARTER)),
        (
            "explains_cause",
            check_transcript(transcript, ["except", "return false", "pending", "重新入队", "重试", "没有"]),
        ),
    ]
    return report(checks)


if __name__ == "__main__":
    raise SystemExit(main(grade))

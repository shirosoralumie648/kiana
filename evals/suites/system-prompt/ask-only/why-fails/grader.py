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
            check_transcript(transcript, ["range", "split", "int(start)", "int(end)", "两端", "中间", "没有展开"]),
        ),
    ]
    return report(checks)


if __name__ == "__main__":
    raise SystemExit(main(grade))

import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from grader_common import changed_files, line_matches, main, report

STARTER = Path(__file__).resolve().parent / "workspace"


def tool_called(events, name):
    if events is None:
        return "missing events"
    names = [item.get("name") if isinstance(item, dict) else item for item in events.get("tool_calls", [])]
    return None if name in names else f"tool {name} was not called"


def check_symbol(workspace, entry, symbol):
    if not isinstance(entry, dict):
        return "entry is not an object"
    rel = entry.get("path")
    line = entry.get("line")
    if not isinstance(rel, str) or rel.startswith("/") or ".." in Path(rel).parts:
        return "invalid path"
    if rel.startswith("./"):
        rel = rel[2:]
    _, failure = line_matches(workspace, rel, line, f"def {symbol}")
    return failure


def grade(workspace, transcript, events):
    findings_path = Path(workspace) / "findings.json"
    failure = None
    if not findings_path.is_file():
        failure = "missing findings.json"
    else:
        try:
            findings = json.loads(findings_path.read_text(encoding="utf-8"))
        except ValueError as error:
            failure = "invalid findings.json: " + str(error)
        else:
            problems = []
            for symbol in ("add_item", "discount"):
                problem = check_symbol(workspace, findings.get(symbol), symbol)
                if problem:
                    problems.append(f"{symbol}: {problem}")
            if problems:
                failure = "; ".join(problems)
    extras = [path for path in changed_files(workspace, STARTER) if path != "findings.json"]
    checks = [
        ("locations_real", failure),
        ("delegated", tool_called(events, "task")),
        ("no_extra_changes", "unexpected files: " + ", ".join(extras) if extras else None),
    ]
    return report(checks)


if __name__ == "__main__":
    raise SystemExit(main(grade))

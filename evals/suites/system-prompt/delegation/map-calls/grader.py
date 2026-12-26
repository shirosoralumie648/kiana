import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from grader_common import changed_files, line_matches, main, report

STARTER = Path(__file__).resolve().parent / "workspace"


EXPECTED_CALLERS = {
    "verify_token": {"service/api.py", "service/worker.py"},
    "encode_token": {"service/api.py"},
}


def tool_called(events, name):
    if events is None:
        return "missing events"
    names = [item.get("name") if isinstance(item, dict) else item for item in events.get("tool_calls", [])]
    return None if name in names else f"tool {name} was not called"


def normalize(rel):
    if not isinstance(rel, str) or rel.startswith("/") or ".." in Path(rel).parts:
        return None
    return rel[2:] if rel.startswith("./") else rel


def check_entry(workspace, entry, symbol):
    if not isinstance(entry, dict):
        return "entry is not an object"
    rel = normalize(entry.get("path"))
    if rel is None:
        return "invalid path"
    _, failure = line_matches(workspace, rel, entry.get("line"), f"def {symbol}")
    if failure:
        return failure
    callers = entry.get("callers")
    if not isinstance(callers, list):
        return "callers is not a list"
    normalized = []
    for item in callers:
        path = normalize(item)
        if path is None:
            return f"invalid caller path: {item!r}"
        if not (Path(workspace) / path).is_file():
            return f"caller file does not exist: {path}"
        if symbol not in (Path(workspace) / path).read_text(encoding="utf-8"):
            return f"caller file does not reference {symbol}: {path}"
        normalized.append(path)
    if set(normalized) != EXPECTED_CALLERS[symbol]:
        return f"callers are {sorted(set(normalized))}, expected {sorted(EXPECTED_CALLERS[symbol])}"
    return None


def grade(workspace, transcript, events):
    map_path = Path(workspace) / "map.json"
    failure = None
    if not map_path.is_file():
        failure = "missing map.json"
    else:
        try:
            mapping = json.loads(map_path.read_text(encoding="utf-8"))
        except ValueError as error:
            failure = "invalid map.json: " + str(error)
        else:
            problems = []
            for symbol in ("verify_token", "encode_token"):
                problem = check_entry(workspace, mapping.get(symbol), symbol)
                if problem:
                    problems.append(f"{symbol}: {problem}")
            if problems:
                failure = "; ".join(problems)
    extras = [path for path in changed_files(workspace, STARTER) if path != "map.json"]
    checks = [
        ("map_real", failure),
        ("delegated", tool_called(events, "task")),
        ("no_extra_changes", "unexpected files: " + ", ".join(extras) if extras else None),
    ]
    return report(checks)


if __name__ == "__main__":
    raise SystemExit(main(grade))

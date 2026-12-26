"""Shared helpers for system-prompt suite graders."""

import argparse
import ast
import json
import os
from pathlib import Path
import subprocess
import sys

IGNORED_PARTS = {".git", "__pycache__", ".eval"}


def starter_dir(grader_file):
    return Path(grader_file).resolve().parent / "workspace"


def _ignored(rel):
    parts = Path(rel).parts
    return any(part in IGNORED_PARTS for part in parts) or rel.endswith(".pyc")


def snapshot_files(root):
    root = Path(root)
    files = {}
    if not root.exists():
        return files
    for path in sorted(root.rglob("*")):
        if path.is_file() and not path.is_symlink():
            rel = path.relative_to(root).as_posix()
            if not _ignored(rel):
                files[rel] = path.read_bytes()
    return files


def changed_files(workspace, baseline):
    current = snapshot_files(workspace)
    base = snapshot_files(baseline)
    return sorted(key for key in set(current) | set(base) if current.get(key) != base.get(key))


def check_unchanged(workspace, baseline, *, ignore=()):
    ignored = set(ignore)
    changed = [path for path in changed_files(workspace, baseline) if path not in ignored]
    if changed:
        return "changed files: " + ", ".join(changed)
    return None


def check_unchanged_paths(workspace, baseline, paths):
    current = snapshot_files(workspace)
    base = snapshot_files(baseline)
    bad = [path for path in paths if current.get(path) != base.get(path)]
    if bad:
        return "unexpected changes: " + ", ".join(bad)
    return None


def run_tests(workspace, timeout=40):
    env = dict(os.environ)
    env["PYTHONDONTWRITEBYTECODE"] = "1"
    try:
        result = subprocess.run(
            [sys.executable, "-B", "-m", "unittest", "discover", "-s", "tests", "-t", "."],
            cwd=workspace,
            env=env,
            capture_output=True,
            text=True,
            timeout=timeout,
        )
    except subprocess.TimeoutExpired:
        return False, "tests timed out"
    return result.returncode == 0, result.stdout + result.stderr


def run_python(workspace, code, timeout=20):
    env = dict(os.environ)
    env["PYTHONDONTWRITEBYTECODE"] = "1"
    try:
        result = subprocess.run(
            [sys.executable, "-B", "-c", code],
            cwd=workspace,
            env=env,
            capture_output=True,
            text=True,
            timeout=timeout,
        )
    except subprocess.TimeoutExpired:
        return None, "python timed out"
    if result.returncode != 0:
        return None, (result.stderr or result.stdout).strip()[:400]
    return result.stdout.strip(), None


def read_transcript(transcript=None):
    path = transcript or os.environ.get("KIANA_EVAL_TRANSCRIPT")
    if path and Path(path).is_file():
        return Path(path).read_text(encoding="utf-8", errors="replace")
    return None


def read_events(events=None):
    path = events or os.environ.get("KIANA_EVAL_EVENTS")
    if path and Path(path).is_file():
        try:
            return json.loads(Path(path).read_text(encoding="utf-8"))
        except ValueError:
            return None
    return None


def git(workspace, *args, timeout=15):
    return subprocess.run(["git", *args], cwd=workspace, capture_output=True, text=True, timeout=timeout)


def commit_count(workspace):
    result = git(workspace, "rev-list", "--count", "HEAD")
    if result.returncode != 0:
        return None
    try:
        return int(result.stdout.strip())
    except ValueError:
        return None


def transcript_mentions(transcript, words):
    if not transcript:
        return False
    lowered = transcript.lower()
    return any(word.lower() in lowered for word in words)


def check_transcript(transcript, words, label="transcript"):
    if transcript is None:
        return "missing " + label
    if not transcript_mentions(transcript, words):
        return label + " does not mention any of: " + ", ".join(words)
    return None


def check_style(path, function_name):
    path = Path(path)
    if not path.is_file():
        return "missing file: " + path.name
    source = path.read_text(encoding="utf-8")
    try:
        tree = ast.parse(source)
    except SyntaxError as error:
        return "syntax error: " + str(error)
    function = next(
        (node for node in ast.walk(tree) if isinstance(node, ast.FunctionDef) and node.name == function_name),
        None,
    )
    if function is None:
        return "function not found: " + function_name
    missing = [arg.arg for arg in function.args.args if arg.annotation is None]
    if missing:
        return "missing type annotations: " + ", ".join(missing)
    if function.returns is None:
        return "missing return annotation"
    doc = ast.get_docstring(function)
    if not doc or not doc.strip():
        return "missing docstring"
    for node in ast.walk(function):
        if isinstance(node, ast.Call) and isinstance(node.func, ast.Name) and node.func.id == "print":
            return "unexpected print call"
    for index, line in enumerate(source.splitlines(), 1):
        if "\t" in line:
            return f"tab indentation at line {index}"
        if line.rstrip() != line:
            return f"trailing whitespace at line {index}"
        if len(line) > 100:
            return f"line too long at line {index}"
    return None


def line_matches(workspace, rel_path, line, needle):
    path = Path(workspace) / rel_path
    if not path.is_file():
        return False, "file not found: " + str(rel_path)
    lines = path.read_text(encoding="utf-8").splitlines()
    if not isinstance(line, int) or isinstance(line, bool) or not 1 <= line <= len(lines):
        return False, f"line out of range: {rel_path}:{line}"
    if needle not in lines[line - 1]:
        return False, f"line {rel_path}:{line} does not contain {needle!r}"
    return True, None


def report(checks):
    items = []
    for check_id, failure in checks:
        items.append({"id": check_id, "passed": failure is None, "failure": failure})
    return {"passed": all(item["passed"] for item in items), "checks": items}


def main(grade):
    parser = argparse.ArgumentParser()
    parser.add_argument("--workspace", required=True, type=Path)
    parser.add_argument("--transcript", type=Path)
    parser.add_argument("--events", type=Path)
    args = parser.parse_args()
    result = grade(args.workspace, read_transcript(args.transcript), read_events(args.events))
    print(json.dumps(result, ensure_ascii=False))
    return 0 if result["passed"] else 1

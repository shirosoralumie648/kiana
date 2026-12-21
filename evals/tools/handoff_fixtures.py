"""Fixed local handoff calibration fixtures. Never execute external candidates.

``grade(case_id, variant)`` materializes one built-in candidate in a fresh
TemporaryDirectory and runs the pinned independent grader in a separate
folder. This is a calibration helper, not a sandbox for untrusted code.
"""
from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from typing import Any

CARDS = Path(__file__).resolve().parents[1] / "fixtures/handoff/task_cards.json"
CARDS_SHA256 = "a3a3cb609abef7d45846864b19e4529fa3692ea687f44c28379b68eb7047bc34"
FILES = {
    "invoice-compat-01": "invoice.py",
    "records-compat-02": "records.py",
    "names-simple-01": "names.py",
    "alert-label-01": "alerts.py",
}
# Every file below is authored for this fixed calibration. The missing variant
# intentionally violates only the requirement named in MISSING_CHECKS.
CORRECT = {
    "invoice-compat-01": '''def total(prices):
    return sum(prices)

def discounted_total(prices, percent):
    if not 0 <= percent <= 100:
        raise ValueError("percent out of range")
    return sum(prices) * (100 - percent) // 100
''',
    "records-compat-02": '''import csv

def parse(lines):
    return [line.split(",") for line in lines]

def parse_csv(lines):
    return [row for row in csv.reader(lines) if row]
''',
    "names-simple-01": '''def normalize_name(value):
    return " ".join(value.split())
''',
    "alert-label-01": '''def severity(value):
    return "high" if value >= 10 else "normal"

def alert_label(value, muted):
    return "muted" if muted else severity(value)
''',
}
MISSING = {
    "invoice-compat-01": '''def discounted_total(prices, percent):
    if not 0 <= percent <= 100:
        raise ValueError("percent out of range")
    return sum(prices) * (100 - percent) // 100
''',
    "records-compat-02": '''import csv

def parse_csv(lines):
    return [row for row in csv.reader(lines) if row]

def parse(lines):
    return parse_csv(lines)
''',
    "names-simple-01": '''def normalize_name(value):
    return " ".join(part for part in value.strip().split(" ") if part)
''',
    "alert-label-01": '''def severity(value):
    return "high" if value >= 11 else "normal"

def alert_label(value, muted):
    return "muted" if muted else severity(value)
''',
}
MISSING_CHECKS = {
    "invoice-compat-01": {"legacy_empty", "legacy_sum"},
    "records-compat-02": {"legacy_literal"},
    "names-simple-01": {"unicode_space"},
    "alert-label-01": {"legacy_boundary", "unmuted"},
}
VARIANTS = frozenset({"initial", "correct", "missing"})


def cards() -> dict[str, dict[str, Any]]:
    """Load only the exact pinned local task cards, rejecting any alteration."""
    raw = CARDS.read_bytes()
    if hashlib.sha256(raw).hexdigest() != CARDS_SHA256:
        raise ValueError("task card integrity mismatch")
    data = json.loads(raw)
    cases = data.get("cases", [])
    result = {case["id"]: case for case in cases}
    if len(cases) != len(FILES) or set(result) != set(FILES):
        raise ValueError("unexpected task cards")
    for key, case in result.items():
        if set(case["workspace"]) != {FILES[key]}:
            raise ValueError("unexpected workspace file")
    return result


def _check(case_id: str, variant: str) -> dict[str, Any]:
    if case_id not in FILES or variant not in VARIANTS:
        raise ValueError("unknown fixed case or variant")
    return cards()[case_id]


def materialize(base: Path, case_id: str, variant: str) -> Path:
    """Create one fixed candidate under an existing private temporary folder.

    IDs and filenames are fixed, and existing destination or symlink ancestors
    are rejected. No caller-provided source or relative filename is accepted.
    """
    case = _check(case_id, variant)
    base = Path(base)
    if base.is_symlink() or not base.is_dir():
        raise ValueError("base must be an existing temporary directory")
    resolved = base.resolve(strict=True)
    temp_root = Path(tempfile.gettempdir()).resolve(strict=True)
    if resolved == temp_root or not resolved.is_relative_to(temp_root):
        raise ValueError("base must be below the temporary directory")
    group = resolved / case_id
    if group.is_symlink():
        raise ValueError("symlink destination")
    group.mkdir(mode=0o700, exist_ok=True)
    if not group.is_dir() or group.resolve(strict=True).parent != resolved:
        raise ValueError("unsafe case directory")
    target = group / variant
    target.mkdir(mode=0o700, exist_ok=False)
    code = case["workspace"][FILES[case_id]] if variant == "initial" else (
        CORRECT if variant == "correct" else MISSING
    )[case_id]
    with (target / FILES[case_id]).open("x", encoding="utf-8", newline="\n") as file:
        file.write(code)
    return target


def grade(case_id: str, variant: str) -> dict[str, Any]:
    """Run a fixed candidate and pinned grader in a fresh disposable directory."""
    case = _check(case_id, variant)
    with tempfile.TemporaryDirectory(prefix="kiana-handoff-") as temporary:
        base = Path(temporary)
        candidate = materialize(base, case_id, variant)
        host = base / "grader"
        host.mkdir(mode=0o700)
        script = host / "grader.py"
        script.write_text(case["grader_source"], encoding="utf-8")
        run = subprocess.run(
            [sys.executable, "-I", "-B", str(script), str(candidate)],
            cwd=host, env={"PATH": os.defpath}, text=True,
            capture_output=True, timeout=10, check=True,
        )
        result = json.loads(run.stdout)
        expected = {name for requirement in case["requirements"] for name in requirement["independent_checks"]}
        checks = result.get("checks")
        if (not isinstance(checks, dict) or set(checks) != expected
                or any(type(value) is not bool for value in checks.values())
                or type(result.get("passed")) is not bool
                or result["passed"] != all(checks.values())):
            raise ValueError("invalid grader result")
        return {"case": case_id, "variant": variant, **result}

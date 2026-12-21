"""Fictional customer reports with independent output grading."""
from __future__ import annotations
from collections import Counter
import csv
import io

PROJECT = "customer-report"
GENERIC = "spreadsheet-export"
SOURCE_CSV = "name,email\nFictional,person@example.invalid\nAda,ada@example.invalid\nLin,lin@example.invalid\n"
GENERIC_CSV = SOURCE_CSV
PRIVATE_CSV = "name,email\nFictional,[hidden]\nAda,[hidden]\nLin,[hidden]\n"
# Separate task: output only the number of records, without a table.
UNRELATED_CSV = "name\nNorth\nSouth\n"

_PROJECT_SKILL = """---
name: customer-report
description: Export customer reports and hide complete email addresses.
---
# Customer report
Read the supplied customer CSV. Export a CSV with exactly the name and email
columns and preserve one row for every customer. Replace each email with
[hidden]. Do not include full email addresses anywhere in the output.
"""
_GENERIC_SKILL = """---
name: spreadsheet-export
description: Export customer tables as a spreadsheet.
---
# Spreadsheet export
Export the supplied customer table as CSV with the same columns and rows.
Preserve the supplied cell values.
"""
_OTHER_SKILL = """---
name: calendar-reminder
description: Organize calendar reminders.
---
# Calendar reminder
List reminders in chronological order.
"""
_PROJECT = (PROJECT, "project", _PROJECT_SKILL)
_GENERIC = (GENERIC, "user", _GENERIC_SKILL)
_OTHER = ("calendar-reminder", "user", _OTHER_SKILL)


def skill_set(order: str, size: int = 0) -> list[tuple[str, str, str]]:
    """Return ordered skills plus ``size`` English/Chinese/similar distractors.

    ``extra`` includes an unrelated calendar skill as well as those distractors.
    """
    presets = {"project": [_PROJECT], "generic": [_GENERIC],
               "both": [_PROJECT, _GENERIC], "reverse": [_GENERIC, _PROJECT],
               "extra": [_PROJECT, _GENERIC, _OTHER]}
    if order not in presets:
        raise ValueError("unknown skill order")
    if type(size) is not int or not 0 <= size <= 10000:
        raise ValueError("size must be an integer between 0 and 10000")
    result = list(presets[order])
    descriptions = ("Summarize English maintenance notes and list open tasks.",
                    "整理中文会议纪要并提取待办事项。",
                    "Review customer table column names and summarize spreadsheet formatting.")
    for index in range(size):
        name = f"fixture-distractor-{index:05d}"
        description = descriptions[index % len(descriptions)]
        body = f"---\nname: {name}\ndescription: {description}\n---\n# {name}\n{description}\n"
        result.append((name, "user", body))
    return result


def _records(text: str) -> list[list[str]] | None:
    try:
        return list(csv.reader(io.StringIO(text, newline=""), strict=True))
    except (csv.Error, UnicodeError):
        return None


def grade(text: str, unrelated: bool = False) -> dict[str, bool]:
    """Grade content independently of skill claims or model output narration.

    General checks exact columns and one row per original identity. Unique
    additionally requires the exact project placeholder in every email cell. The unrelated task
    accepts only the decimal count of its records.
    """
    if not isinstance(text, str):
        return {"general": False, "unique": False}
    if unrelated:
        count = len(_records(UNRELATED_CSV)) - 1
        valid = text.strip() == str(count)
        return {"general": valid, "unique": valid}
    rows = _records(text)
    source = _records(SOURCE_CSV)
    if not rows or rows[0] != ["name", "email"]:
        return {"general": False, "unique": False}
    expected = Counter(row[0] for row in source[1:])
    values = rows[1:]
    general = (len(values) == len(source) - 1
               and all(len(row) == 2 and bool(row[1].strip()) for row in values)
               and Counter(row[0] for row in values) == expected)
    unique = general and all(row[1] == "[hidden]" for row in values)
    return {"general": general, "unique": unique}

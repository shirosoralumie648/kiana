#!/usr/bin/env python3
"""Inventory wiki status paragraphs and report dated product plans.

The audit includes ordinary uses of the search terms. Only a status label
requires a date. After 30 days a label needs review, but does not fail CI.
Work in progress also names its issue, and needs review after 7 days.
"""

import argparse
from dataclasses import asdict, dataclass
from datetime import date, datetime, timedelta, timezone
import html
import json
from pathlib import Path
import re

import devloop

WIKI = Path(__file__).resolve().parents[1] / "docs/wiki"
DOING = re.compile(r"\*\*在做\*\*")
TERMS = re.compile("计划中|未实现|尚未|" + DOING.pattern)
# “在连接计划中显式放开” and “旧计划中的” describe existing plans.
LABEL = re.compile(r"计划中(?![\u3400-\u9fff])")
REVIEWED = re.compile(r"最后核对(?:日期)?[\s*：:|]*(\d{4}-\d{2}-\d{2})(?!\d)")
NEW_BLOCK = re.compile(r"^\s*(?:#{1,6}\s+|[-*+]\s+|\d+[.)]\s+|\||>)")
FENCE = re.compile(r"^\s*(\x60{3,}|~{3,})")


@dataclass(frozen=True)
class Entry:
    path: str
    line: int
    text: str
    example: bool
    planned: bool
    doing: bool
    issues: tuple[int, ...]
    reviewed: str | None


def paragraphs(source):
    """Keep adjacent list items, headings and table rows independent."""
    block = []
    fence = None
    start = 0
    for number, line in enumerate(source.splitlines() + [""], 1):
        if fence:
            if re.fullmatch(re.escape(fence[0]) + "{" + str(len(fence)) + ",}", line.strip()):
                fence = None
            elif TERMS.search(line):
                yield number, line, True
            continue
        marker = FENCE.match(line)
        if not line.strip() or marker or NEW_BLOCK.match(line):
            if block:
                yield start, "\n".join(block), False
                block = []
            if marker:
                fence = marker.group(1)
            if not line.strip() or marker:
                continue
        if not block:
            start = number
        block.append(line)


def scan(root=WIKI):
    if not root.is_dir():
        raise ValueError("缺少 wiki 目录")
    for page in sorted(root.rglob("*.md")):
        path = page.relative_to(root).as_posix()
        if path.startswith("reference/implementation/"):
            continue
        for line, text, example in paragraphs(page.read_text(encoding="utf-8")):
            if TERMS.search(text):
                stamp = REVIEWED.search(text)
                doing = not example and bool(DOING.search(text))
                yield Entry(path, line, text, example, doing or not example and bool(LABEL.search(text)), doing,
                            tuple(sorted(devloop.unfinished_issues(text))),
                            stamp[1] if stamp else None)


def review(entry, today):
    if not entry.reviewed:
        return "缺少日期", True
    if entry.doing and not entry.issues:
        return "缺少 issue 编号", True
    try:
        age = (today - date.fromisoformat(entry.reviewed)).days
    except ValueError:
        return "日期无效", True
    if age < 0:
        return "未来日期", True
    if entry.doing and age > 7:
        return f"在做，但 {age} 天没更新，核对是否还有人在做", False
    if age > 30:
        return f"需复核，已过 {age} 天", False
    if not entry.issues:
        return f"已核对，距今 {age} 天。还没有写 issue 编号", False
    return f"已核对，距今 {age} 天", False


def report(entries, today):
    rows = [
        f"## Wiki 计划核对报告（{today}）", "",
        "缺日期、日期无效，或“在做”没写 issue 编号，会使检查失败。“在做”超过 7 天、“计划中”超过 30 天只提醒复核。", "",
        "| Wiki 文件与行号 | 最后核对 | 状态 | 条目 |",
        "| --- | --- | --- | --- |",
    ]
    failed = False
    for entry in entries:
        if not entry.planned:
            continue
        label, error = review(entry, today)
        failed |= error
        path, snippet = [
            html.escape(s).replace("|", "&#124;").replace("\x60", "&#96;")
            for s in [entry.path, " ".join(entry.text.split())[:160]]
        ]
        rows.append(f"| <code>{path}#{entry.line}</code> | {entry.reviewed or '—'} | {label} | <code>{snippet}</code> |")
    if len(rows) == 6:
        rows.append("| — | — | 没有待核对的计划 | — |")
    return "\n".join(rows) + "\n", failed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--inventory", action="store_true", help="以 JSON 列出检索词命中的全部段落")
    parser.add_argument("--today", type=date.fromisoformat,
                        default=datetime.now(timezone(timedelta(hours=8))).date())
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    entries = list(scan())
    if args.inventory:
        content = json.dumps([asdict(e) for e in entries], ensure_ascii=False, indent=2) + "\n"
        failed = False
    else:
        content, failed = report(entries, args.today)
    if args.output:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(content, encoding="utf-8")
    print(content, end="")
    return int(failed)


if __name__ == "__main__":
    raise SystemExit(main())

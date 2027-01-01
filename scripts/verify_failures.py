"""从 nextest 日志分别汇报 SIGABRT 和普通失败：verify_failures.py 日志文件"""

from pathlib import Path
import re
import sys

ANSI = re.compile(r"\x1b\[[0-9;]*m")
STAMP = re.compile(r"^\ufeff?\d{4}-\d\d-\d\dT[\d:.]+Z ")
# 中间重试的进度是 (────)，只有最终结果有数字。Summary 后还会重放失败行。
FINAL = re.compile(
    r"^\s*(?:TRY \d+ )?(ABRT|SIGABRT|FAIL) \[ *[\d.]+s\]\s+"
    r"\( *\d+/\d+\)\s+(\S+)\s+(.+?)\s*$"
)
SUMMARY = re.compile(
    r"^\s*Summary \[ *[\d.]+s\] (\d+) tests? run: (\d+) passed(?: \([^)]*\))?"
    r"(?:, (\d+) failed)?, \d+ skipped\s*$"
)


def summarize(lines):
    failures = {}
    total = None
    for raw in lines:
        line = STAMP.sub("", ANSI.sub("", raw))
        if match := FINAL.match(line):
            failures[match[2], match[3]] = match[1]
        elif match := SUMMARY.match(line):
            if match[3] or match[1] == match[2]:
                total = int(match[3] or 0)

    ordinary = sum(status == "FAIL" for status in failures.values())
    crashes = len(failures) - ordinary
    counts = f"SIGABRT 崩溃 {crashes} 条，普通失败 {ordinary} 条"
    if total is None or total < len(failures):
        return "失败总数未知" + (f"，已确认{counts}" if failures else "，请查看原始日志")
    if total > len(failures):
        return f"共失败 {total} 条，已确认{counts}，未分类 {total - len(failures)} 条"
    return f"共失败 {total} 条，{counts}"


def report(log):
    try:
        with log.open(encoding="utf-8", errors="replace") as lines:
            return summarize(lines)
    except OSError:
        return f"失败总数未知，无法读取 {log.name}"


if __name__ == "__main__":
    print(report(Path(sys.argv[1])))

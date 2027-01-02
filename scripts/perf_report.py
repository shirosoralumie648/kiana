#!/usr/bin/env python3
"""每晚性能基准：从测量日志收集四个数，维护 30 天趋势和连续两晚回退提醒。"""

import argparse
import datetime
import json
import re
import statistics
import sys
from pathlib import Path

import gate_status

TREND_LABEL = "perf-trend"
REGRESSION_LABEL = "perf-regression"
TREND_TITLE = "性能趋势（每晚更新）"
REGRESSION_TITLE = "性能回退：连续两晚慢 20% 以上"
TREND_DAYS = 30
BASELINE_DAYS = 7
MIN_BASELINE_DAYS = 3
REGRESSION_RATIO = 1.20
CONSECUTIVE_NIGHTS = 2

METRICS = ("help_cold_ms", "first_frame_ms", "transcript_frame_ms", "streaming_frame_ms")
METRIC_NAMES = {
    "help_cold_ms": "`--help` 冷启动",
    "first_frame_ms": "第一屏",
    "transcript_frame_ms": "2,000 行对话一帧",
    "streaming_frame_ms": "流式输出一帧",
}
TABLE_HEADER = "| 日期 | `--help`（冷, ms） | 第一屏（ms） | 2,000 行一帧（ms） | 流式一帧（ms） |"
TABLE_RULE = "| --- | --- | --- | --- | --- |"

MARKER_RE = re.compile(r"<!--\s*perf-history:\s*(\[.*?\])\s*-->", re.S)
STARTUP_PATTERNS = {
    "help_cold_ms": re.compile(r"^--help cold: median ([0-9.]+) ms", re.M),
    "first_frame_ms": re.compile(r"^TUI first frame: median ([0-9.]+) ms", re.M),
}
TRANSCRIPT_PATTERN = re.compile(r"^steady: ([0-9.]+) ms/frame", re.M)
STREAMING_PATTERN = re.compile(r"^streaming: ([0-9.]+) ms/frame", re.M)


class PerfError(Exception):
    """日志缺数、历史损坏或 GitHub API 失败。"""


def _check_date(text):
    try:
        datetime.date.fromisoformat(text)
    except (TypeError, ValueError):
        raise PerfError(f"日期不是 YYYY-MM-DD：{text!r}") from None
    return text


def _today():
    return datetime.datetime.now(datetime.timezone.utc).date().isoformat()


def _read(path):
    try:
        return Path(path).read_text(encoding="utf-8")
    except OSError as error:
        raise PerfError(f"读不到日志 {path}：{error}") from error


def _parse(pattern, text, name):
    found = pattern.findall(text)
    if not found:
        raise PerfError(f"日志里找不到 {name}")
    return float(found[-1])


def parse_startup_log(text):
    return {name: _parse(pattern, text, name) for name, pattern in STARTUP_PATTERNS.items()}


def parse_transcript_log(text):
    return _parse(TRANSCRIPT_PATTERN, text, "transcript_frame_ms")


def parse_streaming_log(text):
    return _parse(STREAMING_PATTERN, text, "streaming_frame_ms")


def collect(startup_logs, transcript_logs, streaming_logs, output, date=None, runner="", run_url=""):
    """从三组日志算出四个指标：每次日志是一次运行，多次运行取 statistics.median。"""
    if not startup_logs or not transcript_logs or not streaming_logs:
        raise PerfError("--startup-log、--transcript-log、--streaming-log 每样都要至少一个")
    samples = {metric: [] for metric in METRICS}
    for path in startup_logs:
        values = parse_startup_log(_read(path))
        for name, value in values.items():
            samples[name].append(value)
    for path in transcript_logs:
        samples["transcript_frame_ms"].append(parse_transcript_log(_read(path)))
    for path in streaming_logs:
        samples["streaming_frame_ms"].append(parse_streaming_log(_read(path)))
    metrics = {metric: statistics.median(samples[metric]) for metric in METRICS}
    payload = {
        "date": _check_date(date or _today()),
        "runner": runner,
        "run_url": run_url,
        "samples": samples,
        "metrics": metrics,
    }
    Path(output).write_text(json.dumps(payload, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(f"写入 {output}：{json.dumps(metrics, ensure_ascii=False)}")
    return payload


def load_record(path, date=None):
    try:
        payload = json.loads(Path(path).read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as error:
        raise PerfError(f"读不了 {path}：{error}") from error
    if not isinstance(payload, dict) or not isinstance(payload.get("metrics"), dict):
        raise PerfError(f"{path} 缺少 metrics")
    record = {"date": _check_date(date or payload.get("date"))}
    for metric in METRICS:
        value = payload["metrics"].get(metric)
        if isinstance(value, bool) or not isinstance(value, (int, float)):
            raise PerfError(f"{path} 的 {metric} 不是数字")
        record[metric] = float(value)
    return record


def parse_history(body):
    """解析 perf-trend issue 的隐藏 perf-history 标记。没有标记是空历史，标记坏了就报错。"""
    text = body or ""
    match = MARKER_RE.search(text)
    if match is None:
        if "perf-history" in text:
            raise PerfError("perf-history 标记不完整")
        return []
    try:
        records = json.loads(match.group(1))
    except json.JSONDecodeError as error:
        raise PerfError(f"perf-history 不是合法 JSON：{error}") from error
    if not isinstance(records, list):
        raise PerfError("perf-history 不是列表")
    history = []
    for record in records:
        if not isinstance(record, dict) or not isinstance(record.get("date"), str):
            raise PerfError("perf-history 的记录缺少 date")
        clean = {"date": _check_date(record["date"])}
        for metric in METRICS:
            value = record.get(metric)
            if isinstance(value, bool) or not isinstance(value, (int, float)):
                raise PerfError(f"perf-history 的 {record['date']} 缺少 {metric}")
            clean[metric] = float(value)
        history.append(clean)
    return history


def merge_history(history, record):
    """同一天重跑替换当天记录，按日期排序，只留最近 TREND_DAYS 天（含当天）。"""
    by_date = {item["date"]: item for item in history}
    by_date[record["date"]] = record
    ordered = [by_date[key] for key in sorted(by_date)]
    anchor = datetime.date.fromisoformat(ordered[-1]["date"])
    cutoff = anchor - datetime.timedelta(days=TREND_DAYS - 1)
    return [item for item in ordered if datetime.date.fromisoformat(item["date"]) >= cutoff]


def table_row(record):
    return "| " + " | ".join([record["date"]] + [f"{record[metric]:.3f}" for metric in METRICS]) + " |"


def render_trend_body(history):
    lines = [
        "每晚在 `ubuntu-24.04` 上用正式版编译设置量四个数，只保留最近 30 天。",
        "",
        TABLE_HEADER,
        TABLE_RULE,
    ]
    lines.extend(table_row(record) for record in history)
    lines += ["", f"<!-- perf-history: {json.dumps(history, ensure_ascii=False, separators=(',', ':'))} -->"]
    return "\n".join(lines) + "\n"


def detect_regressions(history):
    """按连续两晚回退规则找出要提醒的指标。

    取按日期排序后的最后两条记录，要求两天是连续日期（相差 1 天，缺一晚不算）。
    基线 = 这两条之前最多 BASELINE_DAYS 条记录的 median，且之前至少要有 MIN_BASELINE_DAYS
    条记录，否则不提醒。四个指标分别判断：两条记录的值都严格大于 基线 * REGRESSION_RATIO
    才算回退（+20% 正好不算）。
    """
    ordered = sorted(history, key=lambda item: item["date"])
    if len(ordered) < CONSECUTIVE_NIGHTS:
        return []
    previous, latest = ordered[-2], ordered[-1]
    if (datetime.date.fromisoformat(latest["date"]) - datetime.date.fromisoformat(previous["date"])).days != 1:
        return []
    baseline_records = ordered[:-2][-BASELINE_DAYS:]
    if len(baseline_records) < MIN_BASELINE_DAYS:
        return []
    found = []
    for metric in METRICS:
        baseline = statistics.median(item[metric] for item in baseline_records)
        if baseline <= 0:
            continue
        if previous[metric] > baseline * REGRESSION_RATIO and latest[metric] > baseline * REGRESSION_RATIO:
            found.append(
                {
                    "metric": metric,
                    "dates": [previous["date"], latest["date"]],
                    "values": [previous[metric], latest[metric]],
                    "baseline": baseline,
                    "baseline_days": len(baseline_records),
                }
            )
    return found


def _issue_url(number):
    repo = gate_status.slug()
    if repo and number is not None:
        return f"https://github.com/{repo}/issues/{number}"
    return f"#{number}" if number is not None else "（未知）"


def render_regression_body(regressions, trend_number):
    lines = ["连续两晚都比前 7 晚中位数慢 20% 以上：", ""]
    for item in regressions:
        previous, latest = item["values"]
        first, second = item["dates"]
        lines.append(
            f"- {METRIC_NAMES[item['metric']]}：{first} {previous:.3f} ms、{second} {latest:.3f} ms；"
            f"前 {item['baseline_days']} 晚中位数 {item['baseline']:.3f} ms；"
            f"分别高 {(previous / item['baseline'] - 1) * 100:.1f}%、"
            f"{(latest / item['baseline'] - 1) * 100:.1f}%"
        )
    lines += ["", f"趋势表：{_issue_url(trend_number)}", "", "<!-- perf-regression -->"]
    return "\n".join(lines) + "\n"


def _api(path, method="GET", data=None):
    try:
        result = gate_status.api(path, method, data)
    except Exception as error:  # noqa: BLE001 - 统一转成 PerfError，main 非零退出
        raise PerfError(f"GitHub API 调用失败：{method} {path}：{error}") from error
    if result is None:
        raise PerfError(f"GitHub API 调用失败：{method} {path}")
    return result


def _open_issues(label):
    result = _api(f"issues?labels={label}&state=open&per_page=50")
    if not isinstance(result, list):
        raise PerfError(f"issues?labels={label} 没有返回列表")
    return sorted(
        (item for item in result if isinstance(item, dict) and "number" in item), key=lambda item: item["number"]
    )


def _close(number, reason="not_planned"):
    _api(f"issues/{number}", "PATCH", {"state": "closed", "state_reason": reason})


def _ensure_label(label, color, description):
    try:
        gate_status.api("labels", "POST", {"name": label, "color": color, "description": description})
    except Exception as error:  # noqa: BLE001 - 统一转成 PerfError
        raise PerfError(f"创建标签 {label} 失败：{error}") from error


def update_regression(history, trend_number):
    regressions = detect_regressions(history)
    issues = _open_issues(REGRESSION_LABEL)
    if not regressions:
        for issue in issues:
            _api(f"issues/{issue['number']}/comments", "POST", {"body": "性能回到基线，自动关闭。"})
            _close(issue["number"], "completed")
        return
    body = render_regression_body(regressions, trend_number)
    if issues:
        _api(f"issues/{issues[0]['number']}", "PATCH", {"body": body})
        for extra in issues[1:]:
            _close(extra["number"])
        print(f"更新 perf-regression issue #{issues[0]['number']}")
        return
    _ensure_label(REGRESSION_LABEL, "d93f0b", "连续两晚性能回退")
    made = _api("issues", "POST", {"title": REGRESSION_TITLE, "body": body, "labels": [REGRESSION_LABEL]})
    print(f"新建 perf-regression issue #{made.get('number') if isinstance(made, dict) else '?'}")


def _write_trend(primary, body):
    if primary is not None:
        _api(f"issues/{primary['number']}", "PATCH", {"body": body})
        trend_number = primary["number"]
        print(f"更新 perf-trend issue #{trend_number}")
    else:
        _ensure_label(TREND_LABEL, "1d76db", "每晚性能趋势（最近 30 天）")
        made = _api("issues", "POST", {"title": TREND_TITLE, "body": body, "labels": [TREND_LABEL]})
        trend_number = made.get("number") if isinstance(made, dict) else None
        print(f"新建 perf-trend issue #{trend_number}")
    return trend_number


def report_failure(run_id):
    """只替换表头上方的失败提示，不写入样本或判定性能回退。"""
    repo = gate_status.slug()
    if not repo or run_id <= 0:
        raise PerfError("缺少仓库名或有效的运行编号")
    issues = _open_issues(TREND_LABEL)
    primary = issues[0] if issues else None
    body = (primary.get("body") or "") if primary else render_trend_body([])
    marker = "<!-- perf-measure-failed -->"
    if body.startswith(marker):
        body = body.partition("\n")[2]
    url = f"https://github.com/{repo}/actions/runs/{run_id}"
    _write_trend(primary, f"{marker} **最近一次性能基准未完成**，请查看[运行日志和产物]({url})。\n{body}")
    return 0


def report(input_path, date=None):
    """读 perf.json，更新 perf-trend 的 30 天表，并按连续两晚规则维护 perf-regression。"""
    record = load_record(input_path, date)
    trend_issues = _open_issues(TREND_LABEL)
    primary = trend_issues[0] if trend_issues else None
    for extra in trend_issues[1:]:
        _close(extra["number"])
    history = parse_history(primary.get("body") if primary else "")
    merged = merge_history(history, record)
    trend_number = _write_trend(primary, render_trend_body(merged))
    update_regression(merged, trend_number)
    return 0


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)

    collect_parser = commands.add_parser("collect", help="从三组测量日志算出四个数")
    for kind in ("startup", "transcript", "streaming"):
        collect_parser.add_argument(f"--{kind}-log", action="extend", nargs="+", required=True)
    collect_parser.add_argument("--output", required=True)
    collect_parser.add_argument("--date")
    collect_parser.add_argument("--runner", default="")
    collect_parser.add_argument("--run-url", default="")

    report_parser = commands.add_parser("report", help="更新 30 天趋势和回退 issue")
    report_parser.add_argument("--input", required=True)
    report_parser.add_argument("--date")

    failure_parser = commands.add_parser("failure", help="在趋势表上方标记测量或汇总失败")
    failure_parser.add_argument("--run-id", type=int, required=True)

    args = parser.parse_args(argv)
    try:
        if args.command == "collect":
            collect(
                args.startup_log,
                args.transcript_log,
                args.streaming_log,
                args.output,
                date=args.date,
                runner=args.runner,
                run_url=args.run_url,
            )
            return 0
        if args.command == "failure":
            return report_failure(args.run_id)
        return report(args.input, date=args.date)
    except PerfError as error:
        print(f"perf_report: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())

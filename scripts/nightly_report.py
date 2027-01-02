#!/usr/bin/env python3
"""每晚 Windows / macOS 全量测试和未引用快照检查：收集 JUnit 结果，维护 nightly-red issue。"""

import argparse
from collections import Counter
import json
import os
from pathlib import Path
import re
import subprocess
import xml.etree.ElementTree as ET

import gate_status

PLATFORMS = ("windows", "macos")
NAMES = {"windows": "Windows", "macos": "macOS"}
EXTRA_JOBS = {"snapshots": "未引用快照"}
JUNIT = Path("target/nextest/ci/junit.xml")
FAILURES = Path("scripts/nightly_failures.txt")
LABEL = "nightly-red"
TITLE = "每晚 Windows/macOS 全量测试红了"
MARKER = re.compile(r"<!-- nightly-red run=(\d+) -->")
RED_RESULTS = ("failure", "timed_out")
UNKNOWN_RESULTS = ("cancelled", "skipped")
STATE_LABELS = {"green": "通过", "red": "失败", "unknown": "未完成"}


def platform_name(platform):
    return NAMES.get(platform, str(platform))


def parse_failures(text):
    """解析失败名单。返回 ({platform: {test: reason}}, 错误列表)。"""
    entries = {platform: {} for platform in PLATFORMS}
    errors = []
    for number, raw in enumerate(text.splitlines(), 1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        parts = line.split(maxsplit=2)
        if len(parts) < 3:
            errors.append(f"nightly_failures.txt:{number}: 需要“平台 测试名 原因”三部分")
            continue
        platform, test, reason = parts[0], parts[1], parts[2].strip()
        if platform not in PLATFORMS:
            errors.append(f"nightly_failures.txt:{number}: 平台只能是 windows 或 macos，不是 {platform}")
            continue
        if not reason:
            errors.append(f"nightly_failures.txt:{number}: 缺少原因")
            continue
        if test in entries[platform]:
            errors.append(f"nightly_failures.txt:{number}: 重复的 {platform} {test}")
            continue
        entries[platform][test] = reason
    return entries, errors


def read_failures(path=FAILURES):
    try:
        text = Path(path).read_text(encoding="utf-8")
    except OSError as error:
        return {platform: {} for platform in PLATFORMS}, [f"读不到失败名单 {path}：{error}"]
    return parse_failures(text)


def read_junit(path=JUNIT):
    """读取 nextest 的 JUnit。返回 (结果字典, 错误)。"""
    try:
        root = ET.parse(path).getroot()
    except FileNotFoundError:
        return None, f"没有找到测试报告 {path}"
    except (ET.ParseError, OSError) as error:
        return None, f"测试报告读不了：{error}"
    cases = list(root.iter("testcase"))
    expected = root.get("tests")
    if expected is None or not expected.isdigit():
        return None, f"测试报告不完整：根节点没有有效的 tests 数（{expected!r}）"
    if int(expected) != len(cases):
        return None, f"测试报告不完整：根节点写 {expected} 条，实际读到 {len(cases)} 条"
    passed, failed, skipped, flaky = [], [], [], []
    for case in cases:
        name = f"{case.get('classname') or ''}::{case.get('name') or ''}"
        tags = {child.tag for child in case}
        if tags & {"failure", "error"}:
            failed.append(name)
        elif "skipped" in tags:
            skipped.append(name)
        else:
            passed.append(name)
            if tags & {"flakyFailure", "flakyError"}:
                flaky.append(name)
    return {"passed": passed, "failed": failed, "skipped": skipped, "flaky": flaky}, None


def build_summary(platform, sha, exit_code, report, junit_error, allowed, failure_errors):
    summary = {
        "platform": platform,
        "sha": sha,
        "ok": False,
        "ran": 0,
        "skipped": 0,
        "passed": 0,
        "failed": 0,
        "known_failures": [],
        "new_failures": [],
        "stale_failures": [],
        "error": "",
    }
    problems = list(failure_errors)
    if report is None:
        message = junit_error or "没有测试报告"
        if exit_code != 0:
            message = f"{message}（测试命令退出码 {exit_code}）"
        problems.insert(0, message)
        summary["error"] = "；".join(problems)
        return summary
    passed = report["passed"]
    failed = report["failed"]
    skipped = report["skipped"]
    ran = len(passed) + len(failed)
    known = allowed.get(platform, {})
    failed_set = set(failed)
    known_failures = sorted(name for name in failed_set if name in known)
    new_failures = sorted(name for name in failed_set if name not in known)
    stale_failures = sorted(name for name in known if name not in failed_set)
    summary.update(
        ran=ran,
        skipped=len(skipped),
        passed=len(passed),
        failed=len(failed),
        known_failures=known_failures,
        new_failures=new_failures,
        stale_failures=stale_failures,
    )
    if ran == 0:
        problems.append("没有跑到任何测试")
    if new_failures:
        problems.append(f"名单外失败 {len(new_failures)} 条")
    if stale_failures:
        problems.append(f"名单过期 {len(stale_failures)} 条")
    if exit_code != 0 and not failed:
        problems.append(f"测试命令退出码 {exit_code}，但报告里没有失败用例")
    summary["ok"] = not problems
    summary["error"] = "；".join(problems)
    return summary


def git_head():
    result = subprocess.run(
        ["git", "rev-parse", "HEAD"],
        capture_output=True,
        text=True,
        check=False,
    )
    return result.stdout.strip() if result.returncode == 0 else ""


def summary_lines(summary):
    name = platform_name(summary.get("platform"))
    lines = [
        f"### 每晚 {name} 全量测试",
        "",
        f"- 跑了 {summary.get('ran', 0)} 条，跳过 {summary.get('skipped', 0)} 条（通过 {summary.get('passed', 0)}，失败 {summary.get('failed', 0)}）",
        f"- 名单内失败 {len(summary.get('known_failures') or [])} 条，名单外失败 {len(summary.get('new_failures') or [])} 条，名单过期 {len(summary.get('stale_failures') or [])} 条",
        f"- 状态：{'通过' if summary.get('ok') is True else '失败'}",
    ]
    if summary.get("sha"):
        lines.append(f"- 提交：`{summary['sha'][:12]}`")
    if summary.get("error"):
        lines.append(f"- 原因：{summary['error']}")
    for label, key in (("名单外失败", "new_failures"), ("名单过期", "stale_failures")):
        names = summary.get(key) or []
        if names:
            lines.append(f"- {label}：" + "、".join(f"`{name_}`" for name_ in names))
    return lines


def append_step_summary(lines):
    path = os.environ.get("GITHUB_STEP_SUMMARY")
    if not path:
        return
    with open(path, "a", encoding="utf-8") as handle:
        handle.write("\n".join(lines) + "\n")


def collect(platform, failures_path, summary_path, junit_path, command):
    junit_path = Path(junit_path)
    junit_path.unlink(missing_ok=True)
    env = {key: value for key, value in os.environ.items() if key != "NO_COLOR"}
    run_error = ""
    try:
        exit_code = subprocess.run(command, env=env, check=False).returncode
    except OSError as error:
        exit_code = 127
        run_error = f"测试命令没能运行：{error}"
    sha = git_head()
    allowed, failure_errors = read_failures(failures_path)
    report, junit_error = read_junit(junit_path)
    summary = build_summary(platform, sha, exit_code, report, junit_error, allowed, failure_errors)
    if run_error:
        summary["ok"] = False
        summary["error"] = "；".join(part for part in (run_error, summary["error"]) if part)
    summary_path = Path(summary_path)
    summary_path.parent.mkdir(parents=True, exist_ok=True)
    summary_path.write_text(json.dumps(summary, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    lines = summary_lines(summary)
    append_step_summary(lines)
    print("\n".join(lines))
    output = os.environ.get("GITHUB_OUTPUT")
    if output:
        with open(output, "a", encoding="utf-8") as handle:
            handle.write("artifact=yes\n")
    return 0


def check_summary(summary_path):
    try:
        summary = json.loads(Path(summary_path).read_text(encoding="utf-8"))
    except (OSError, ValueError) as error:
        print(f"读不到摘要 {summary_path}：{error}")
        return 1
    if not isinstance(summary, dict):
        print(f"摘要 {summary_path} 格式不对")
        return 1
    name = platform_name(summary.get("platform"))
    ok = summary.get("ok") is True
    print(
        f"{name}：跑了 {summary.get('ran', 0)} 条，跳过 {summary.get('skipped', 0)} 条，"
        f"通过 {summary.get('passed', 0)}，失败 {summary.get('failed', 0)}，{'通过' if ok else '失败'}"
    )
    if not ok:
        if summary.get("error"):
            print(f"原因：{summary['error']}")
        for label, key in (("名单外失败", "new_failures"), ("名单过期", "stale_failures")):
            for name_ in summary.get(key) or []:
                print(f"- {label}：{name_}")
        return 1
    return 0


def find_summaries(folder):
    """按摘要里的 platform 归类，不看目录名。返回 ({platform: summary}, 错误列表)。"""
    summaries = {}
    errors = []
    folder = Path(folder)
    if not folder.exists():
        return summaries, errors
    for path in sorted(folder.rglob("nightly-summary.json")):
        try:
            summary = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, ValueError) as error:
            errors.append(f"摘要 {path} 读不了：{error}")
            continue
        if not isinstance(summary, dict):
            errors.append(f"摘要 {path} 格式不对")
            continue
        platform = summary.get("platform")
        if platform not in PLATFORMS:
            errors.append(f"摘要 {path} 的 platform 不对：{platform!r}")
            continue
        if platform in summaries:
            errors.append(f"{platform} 有两份摘要，{path} 重复")
            continue
        summaries[platform] = summary
    return summaries, errors


def platform_state(platform, job, summary):
    result = ""
    if isinstance(job, dict):
        result = job.get("result") or job.get("conclusion") or ""
    result = str(result or "unknown")
    state = {
        "platform": platform,
        "name": platform_name(platform),
        "job": result,
        "summary": summary,
        "state": "unknown",
        "reasons": [],
    }
    if summary is None:
        if result == "success":
            state["state"] = "red"
            state["reasons"].append("任务成功但没有摘要")
        elif result in RED_RESULTS:
            state["state"] = "red"
            state["reasons"].append(f"任务 {result}，没有摘要")
        elif result in UNKNOWN_RESULTS:
            state["state"] = "unknown"
            state["reasons"].append(f"任务 {result}，不算绿（没跑完）")
        else:
            state["state"] = "unknown"
            state["reasons"].append(f"任务结果未知（{result}），不算绿")
        return state
    problems = []
    if summary.get("ok") is not True:
        problems.append("摘要显示失败")
    if summary.get("error"):
        problems.append(str(summary["error"]))
    if summary.get("new_failures"):
        problems.append(f"名单外失败 {len(summary['new_failures'])} 条")
    if summary.get("stale_failures"):
        problems.append(f"名单过期 {len(summary['stale_failures'])} 条")
    if problems:
        state["state"] = "red"
        state["reasons"].extend(dict.fromkeys(problems))
        return state
    if result == "success":
        state["state"] = "green"
    elif result in RED_RESULTS:
        state["state"] = "red"
        state["reasons"].append(f"任务 {result}")
    elif result in UNKNOWN_RESULTS:
        state["state"] = "unknown"
        state["reasons"].append(f"任务 {result}，不算绿（没跑完）")
    else:
        state["state"] = "unknown"
        state["reasons"].append(f"任务结果未知（{result}），不算绿")
    return state


def extra_state(name, job):
    result = ""
    if isinstance(job, dict):
        result = job.get("result") or job.get("conclusion") or ""
    result = str(result or "unknown")
    state = {
        "platform": name,
        "name": EXTRA_JOBS[name],
        "job": result,
        "summary": None,
        "state": "unknown",
        "reasons": [],
    }
    if result == "success":
        state["state"] = "green"
    elif result in RED_RESULTS:
        state["state"] = "red"
        state["reasons"].append("未引用快照检查失败")
    elif result in UNKNOWN_RESULTS:
        state["state"] = "unknown"
        state["reasons"].append(f"任务 {result}，不算绿（没跑完）")
    else:
        state["state"] = "unknown"
        state["reasons"].append(f"任务结果未知（{result}），不算绿")
    return state


def cell(text):
    return str(text or "").replace("\n", " ").replace("|", "&#124;")


def table_row(state):
    summary = state["summary"]
    if summary:
        counts = [
            summary.get("ran", 0),
            summary.get("skipped", 0),
            summary.get("passed", 0),
            summary.get("failed", 0),
            len(summary.get("known_failures") or []),
            len(summary.get("new_failures") or []),
            len(summary.get("stale_failures") or []),
        ]
    else:
        counts = ["—"] * 7
    cells = [state["name"], STATE_LABELS[state["state"]]] + [str(value) for value in counts]
    cells.append(_clip(cell("；".join(state["reasons"])), 900))
    return "| " + " | ".join(cells) + " |"


NIGHTLY_VERSION_EVIDENCE = 1


def version_evidence(states, planned_sha):
    errors = []
    if not isinstance(planned_sha, str) or not re.fullmatch(r"[0-9a-f]{40}", planned_sha):
        errors.append("计划提交号缺失或不是完整 SHA")
    for state in states:
        if state["platform"] not in PLATFORMS:
            continue
        summary = state["summary"]
        sha = summary.get("sha") if summary else None
        if not isinstance(sha, str) or not re.fullmatch(r"[0-9a-f]{40}", sha):
            errors.append(f"{state['name']} 摘要缺少完整提交号（{sha!r}）")
        elif sha != planned_sha:
            errors.append(f"{state['name']} 摘要提交 {sha} 与计划提交 {planned_sha} 不一致")
        if sha:
            state["reasons"].append(f"摘要提交：{sha}")
    return errors


def _clip(text, size):
    data = text.encode()
    if len(data) <= size:
        return text
    return data[: size - 3].decode(errors="ignore") + "…"


def _failure_list(states, key, allowed):
    """Each of the three lists has a separate budget for each platform."""
    lines = []
    for state in states:
        failures = (state["summary"] or {}).get(key) or []
        if not failures:
            continue
        platform = state["platform"]
        counts = Counter("::".join(name.split("::", 2)[:2]) for name in failures)
        groups = "、".join(f"`{_clip(name, 100)}` {count} 条" for name, count in counts.most_common(5))
        lines.append(f"- {state['name']} 共 {len(failures)} 条，按测试程序统计（最多列五项） {groups}")
        shown = 0
        remaining = 7000
        for name in failures[:50]:
            reason = allowed.get(platform, {}).get(name, "")
            line = f"  - {state['name']} `{name}`" + (f"（{reason}）" if reason else "")
            remaining -= len(line.encode()) + 1
            if remaining < 0:
                break
            lines.append(line)
            shown += 1
        if shown < len(failures):
            lines.append(
                f"  - 省略 {len(failures) - shown} 条，完整名单见本次运行的 `nightly-{platform}` 产物中的 `nightly-summary.json`。"
            )
    return lines


def issue_body(sha, run_id, run_number, states, allowed, failure_errors, load_errors):
    short = (sha or "未知")[:12]
    repo = gate_status.slug()
    run_url = f"https://github.com/{repo}/actions/runs/{run_id}" if repo else f"运行 {run_id}"
    lines = [
        "`dev` 上的每晚 Windows/macOS 全量测试有失败。它不挡白天的推送，但要在下一次夜间运行前处理。",
        "",
        f"- `dev` 提交：`{short}`",
        f"- 运行：{run_url}",
        "- 本次结果：" + "；".join(f"{state['name']} {STATE_LABELS[state['state']]}" for state in states),
        "",
        "## 各系统结果",
        "",
        "| 系统 | 状态 | 跑了 | 跳过 | 通过 | 失败 | 名单内 | 名单外 | 名单过期 | 说明 |",
        "| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |",
    ]
    lines.extend(table_row(state) for state in states)
    problems = []
    for state in states:
        for reason in state["reasons"]:
            problems.append(f"- {state['name']}：{reason}")
    problems.extend(f"- 摘要：{error}" for error in load_errors)
    problems.extend(f"- 失败名单：{error}" for error in failure_errors)
    if problems:
        lines += ["", "## 哪里不对", ""] + problems
    # Keep totals and the run marker even if a diagnostic contains a whole log.
    lines = [_clip("\n".join(lines), 9000)]
    for key, title, empty in (
        ("new_failures", "新失败（不在 scripts/nightly_failures.txt）", "没有名单外失败。"),
        ("stale_failures", "过期名单（修好或没出现，需要删行）", "没有过期条目。"),
        ("known_failures", "名单内失败", "没有名单内失败。"),
    ):
        lines += ["", f"## {title}", ""]
        lines += _failure_list(states, key, allowed) or [empty]
    lines += [
        "",
        "## 怎么修",
        "",
        "1. 修掉新失败。`scripts/nightly_failures.txt` 里的名单只许变短。",
        "2. 名单过期就删掉对应行，修好的测试不要留在名单里。",
        "3. 在 `dev` 上手动跑一次 `Nightly Windows and macOS tests` 确认。",
        "",
        "这条由 CI 维护，两个系统和未引用快照检查都通过且提交号一致后自动关闭。",
        "",
        f"<!-- nightly-red run={run_number} -->",
    ]
    return "\n".join(lines) + "\n"


def _issue_api(path, method="GET", data=None):
    result = gate_status.api(path, method, data)
    if not isinstance(result, list if method == "GET" else dict):
        raise RuntimeError(f"GitHub 未确认 {method} {path}")
    return result


def record_issue():
    for issue in _issue_api(f"issues?labels={LABEL}&state=open&per_page=5"):
        return issue
    return None


def seen_run(issue):
    found = MARKER.search((issue or {}).get("body") or "")
    return int(found[1]) if found else None


def write_report_summary(states, sha, run_url, run_number, load_errors, failure_errors=()):
    lines = ["## 每晚 Windows/macOS 全量测试", ""]
    for state in states:
        summary = state["summary"]
        if summary:
            lines.append(
                f"- {state['name']}：跑了 {summary.get('ran', 0)} 条，跳过 {summary.get('skipped', 0)} 条，"
                f"{STATE_LABELS[state['state']]}"
            )
        elif state["platform"] in EXTRA_JOBS:
            lines.append(f"- {state['name']}：{STATE_LABELS[state['state']]}")
        else:
            lines.append(f"- {state['name']}：没有摘要，{STATE_LABELS[state['state']]}")
    lines += [
        "",
        "| 系统 | 状态 | 跑了 | 跳过 | 通过 | 失败 | 名单内 | 名单外 | 名单过期 | 说明 |",
        "| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |",
    ]
    lines.extend(table_row(state) for state in states)
    lines += ["", f"- `dev` 提交：`{(sha or '未知')[:12]}`", f"- 运行：{run_url}", f"- 运行编号：{run_number}"]
    lines.extend(f"- 摘要：{error}" for error in load_errors)
    lines.extend(f"- 失败名单：{error}" for error in failure_errors)
    append_step_summary(lines)
    print("\n".join(lines))


def report(run_id=None, run_number=None, results=None, results_dir=None, failures_path=None):
    if run_id is None:
        run_id = os.environ["GITHUB_RUN_ID"]
    if run_number is None:
        run_number = int(os.environ["GITHUB_RUN_NUMBER"])
    else:
        run_number = int(run_number)
    if results is None:
        results = json.loads(os.environ.get("NIGHTLY_RESULTS", "{}"))
    if not isinstance(results, dict):
        results = {}
    if results_dir is None:
        results_dir = os.environ.get("NIGHTLY_RESULTS_DIR", "nightly-results")
    if failures_path is None:
        failures_path = FAILURES
    summaries, load_errors = find_summaries(results_dir)
    states = [platform_state(platform, results.get(platform), summaries.get(platform)) for platform in PLATFORMS]
    states += [extra_state(name, results.get(name)) for name in EXTRA_JOBS]
    sha = os.environ.get("NIGHTLY_PLANNED_SHA", "")
    version_errors = version_evidence(states, sha)
    repo = gate_status.slug()
    run_url = f"https://github.com/{repo}/actions/runs/{run_id}" if repo else f"运行 {run_id}"
    allowed, failure_errors = read_failures(failures_path)
    write_report_summary(states, sha, run_url, run_number, load_errors + version_errors, failure_errors)
    issue = record_issue()
    seen = seen_run(issue)
    if seen is not None and seen > run_number:
        print("已经有更新的结果，这次不改记录。")
        return 0
    all_green = (
        all(state["state"] == "green" for state in states)
        and not load_errors
        and not failure_errors
        and not version_errors
    )
    any_red = any(state["state"] == "red" for state in states) or bool(load_errors) or bool(failure_errors)
    if all_green:
        if issue:
            comment = f"`{(sha or 'dev')[:8]}` 的每晚 Windows/macOS 全量测试变绿了，自动关闭。"
            _issue_api(f"issues/{issue['number']}/comments", "POST", {"body": comment})
            _issue_api(f"issues/{issue['number']}", "PATCH", {"state": "closed", "state_reason": "completed"})
            print(f"每晚检查都通过，关闭 #{issue['number']}")
        else:
            print("每晚检查都通过，没有需要关闭的 nightly-red issue。")
        return 0
    if not any_red:
        print("有系统被取消或没有结果，不能算绿，记录保持不变。")
        return 0
    body = issue_body(sha, run_id, run_number, states, allowed, failure_errors, load_errors + version_errors)
    if issue:
        _issue_api(f"issues/{issue['number']}", "PATCH", {"body": body})
        print(f"更新 nightly-red issue #{issue['number']}")
        return 0
    gate_status.api(
        "labels", "POST", {"name": LABEL, "color": "d93f0b", "description": "每晚 Windows/macOS 全量测试有失败"}
    )
    made = _issue_api("issues", "POST", {"title": TITLE, "body": body, "labels": [LABEL]})
    if not made.get("number"):
        raise RuntimeError("GitHub 没有返回新建的 nightly-red 记录编号")
    twins = sorted(
        item["number"]
        for item in _issue_api(f"issues?labels={LABEL}&state=open&per_page=5")
        if "number" in item
    )
    if twins and made["number"] != twins[0]:
        _issue_api(f"issues/{made['number']}", "PATCH", {"state": "closed", "state_reason": "not_planned"})
    print(f"新建 nightly-red issue #{made['number']}")
    return 0


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)

    collect_parser = commands.add_parser("collect", help="跑测试并收集 JUnit")
    collect_parser.add_argument("--platform", choices=PLATFORMS, required=True)
    collect_parser.add_argument("--failures", default=str(FAILURES))
    collect_parser.add_argument("--summary", required=True)
    collect_parser.add_argument("--junit", default=str(JUNIT))
    collect_parser.add_argument("command_args", nargs=argparse.REMAINDER)

    check_parser = commands.add_parser("check", help="按摘要判断红绿")
    check_parser.add_argument("--summary", required=True)

    commands.add_parser("report", help="维护 nightly-red issue")

    args = parser.parse_args(argv)
    if args.command == "collect":
        command = list(args.command_args)
        if command and command[0] == "--":
            command = command[1:]
        if not command:
            parser.error("collect 需要在 -- 后面写要跑的命令")
        return collect(args.platform, args.failures, args.summary, args.junit, command)
    if args.command == "check":
        return check_summary(args.summary)
    try:
        return report()
    except Exception as error:
        print(f"::error::没能更新每晚测试记录（{type(error).__name__}） {error}")
        return 1


if __name__ == "__main__":
    raise SystemExit(main())

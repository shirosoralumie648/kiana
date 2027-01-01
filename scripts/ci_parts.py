#!/usr/bin/env python3
"""把一大组测试分给几台机器跑，再把 nextest 的几份报告合成一份。工作流里这样用：

  python3 scripts/ci_parts.py pick 'scripts/test_*.py' --part 2/4
  python3 scripts/ci_parts.py merge nextest.xml nextest-1.xml nextest-2.xml

pick 打印这一份要跑的文件，路径相对当前目录。同一组的各份合起来正好是全部文件，不漏也不重。
merge 核对各份报告：清单要一样，每条测试正好在一份里跑过，否则报错。
"""

import argparse
import os
from pathlib import Path
import re
import sys
import xml.etree.ElementTree as ET

import check_tests_wired
import devloop

# 每个文件在 CI 上跑多少秒（2027-01-01，dev 的 a7497fff1），只用来把各份排匀。没写的按 2 秒算。
# 写错或过期只会让各份长短不一，不会漏跑。
SECONDS = {
    "test_unified_terminal.py": 109, "test_session_commands_tui.py": 71, "test_work_team_tui.py": 69,
    "test_interruption_tui.py": 60, "test_chinese_compaction_tui.py": 58, "test_interaction_tui.py": 56,
    "test_agent_tui.py": 52, "test_resource_panels_tui.py": 50, "test_provider_errors_tui.py": 49,
    "test_model_catalog.py": 32, "test_terminal_mouse.py": 29, "test_dispatch_approvals.py": 24,
    "test_agent_preferences.py": 24, "test_file_preview_tui.py": 22, "test_agent_blocks.py": 21,
    "test_compaction_semantics_tui.py": 21, "test_personal_desk_probe.py": 16, "test_check_dev_tools.py": 15,
    "test_upstream_tui.py": 14, "test_composer_paste_tui.py": 14, "test_ultra_work_tui.py": 13,
    "test_product_telemetry.py": 13, "test_release_auto.py": 12, "test_cache_tui.py": 12, "test_image_input.py": 11,
    "test_work_navigation_tui.py": 11, "test_provider_login.py": 11, "test_check_dev_rules.py": 11,
    "test_web_search_tui.py": 10, "test_local_commands_tui.py": 9, "test_work_feed_tui.py": 9,
    "test_check_architecture.py": 7, "test_check_workflows.py": 7, "test_lane_compile.py": 6,
    "test_personal_desk_web.mjs": 51, "test_personal_desk_delivery.mjs": 50, "test_personal_desk_agenda.mjs": 39,
    "test_work_team.mjs": 38, "test_work_team_browser.mjs": 37, "test_personal_desk_reply.mjs": 27,
    "test_personal_desk_dispatch.mjs": 26, "test_personal_desk_adapter.mjs": 23, "test_personal_desk_recovery.mjs": 19,
    "test_work_team_pmp.mjs": 13, "test_personal_desk_decision.mjs": 13, "test_agent_baseline.mjs": 13,
    "test_desk_image_modality.mjs": 11, "test_personal_desk_report.mjs": 9, "test_personal_desk_context.mjs": 8,
    "push.test.mjs": 202, "admin_console.test.mjs": 112, "pm_history_ticket.test.mjs": 72,
    "push_devices.test.mjs": 72, "console_quota.test.mjs": 69, "web_search_billing.test.mjs": 60,
    "pm_planner.test.mjs": 50, "gateway_protocols.test.mjs": 50, "phone.test.mjs": 49, "api_keys.test.mjs": 48,
    "doctor.test.mjs": 47, "pm_cards.test.mjs": 46, "pm_wire.test.mjs": 45, "ops.test.mjs": 44,
    "account.test.mjs": 36, "backup_cli.test.mjs": 34, "backup_management.test.mjs": 33, "capabilities.test.mjs": 32,
    "pm_web.test.mjs": 32, "models.test.mjs": 27, "account_security.test.mjs": 27, "notifications.test.mjs": 27,
    "console_devices_requests.test.mjs": 23, "model_console.test.mjs": 23, "executor.test.mjs": 21,
    "catalog_feed.test.mjs": 17, "deploy.test.mjs": 14, "cli.test.mjs": 14, "pm_receipt_784.test.mjs": 12,
    "web.test.mjs": 12, "product_dashboard.test.mjs": 11, "backup.test.mjs": 11,
}
ELSEWHERE = "different partition"  # nextest 在报告里这样写留给别的份跑的测试


def split(files, parts):
    """Deal the files out, longest first, always to the part with the least to do."""
    shares = [(0, number, []) for number in range(parts)]
    for path in sorted(files, key=lambda path: (-SECONDS.get(path.name, 2), path.name)):
        seconds, number, chosen = min(shares, key=lambda share: share[:2])
        shares[number] = (seconds + SECONDS.get(path.name, 2), number, [*chosen, path])
    return [sorted(chosen) for _, _, chosen in shares]


def pick(pattern, part, root=devloop.ROOT):
    number, parts = map(int, re.fullmatch(r"(\d+)/(\d+)", part).groups())
    files = [path for path in root.glob(pattern) if path.relative_to(root).as_posix() not in check_tests_wired.BY_HAND]
    chosen = split(files, parts)[number - 1] if 0 < number <= parts else []
    if not chosen:
        raise ValueError(f"{pattern} 的第 {part} 份是空的")
    return chosen


def merge(reports):
    """One nextest report out of the parts of one run."""
    found, names, seconds = {}, [], 0.0
    for report in reports:
        root = ET.parse(report).getroot()
        seconds += float(root.get("time", "0"))
        names.append(set())
        for suite in root.iter("testsuite"):
            for case in suite.iter("testcase"):
                key = suite.get("name"), case.get("name")
                names[-1].add(key)
                skipped = case.find("skipped")
                if skipped is None or ELSEWHERE not in (skipped.get("message") or ""):
                    found.setdefault(key, []).append(case)
    every = set().union(*names)
    if not every or any(listed != every for listed in names):
        raise ValueError("各份报告里的测试清单不一样，或者是空的")
    # A test that nobody may run is skipped in every part. Any other test belongs to exactly one.
    wrong = sorted(key for key in every if len(found.get(key, ())) != 1
                   and not (found.get(key) and all(case.find("skipped") is not None for case in found[key])))
    if wrong:
        raise ValueError(f"{len(wrong)} 条测试没有正好跑一次，例如 {' '.join(wrong[0])}")
    cases = [found[key][0] for key in sorted(every)]

    def count(*tags):
        return str(sum(any(case.find(tag) is not None for tag in tags) for case in cases))
    merged = ET.Element("testsuites", name="nextest-run", tests=str(len(cases)), skipped=count("skipped"),
                        failures=count("failure"), errors=count("error"), time=f"{seconds:.3f}")
    suites = {}
    for (suite, _), case in zip(sorted(every), cases):
        if suite not in suites:
            suites[suite] = ET.SubElement(merged, "testsuite", name=suite)
        suites[suite].append(case)
    return ET.ElementTree(merged)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    one = commands.add_parser("pick")
    one.add_argument("pattern", help="相对仓库根目录")
    one.add_argument("--part", required=True, help="第几份/共几份，例如 2/4")
    both = commands.add_parser("merge")
    both.add_argument("output", type=Path)
    both.add_argument("reports", type=Path, nargs="+")
    args = parser.parse_args()
    try:
        if args.command == "pick":
            print("\n".join(os.path.relpath(path) for path in pick(args.pattern, args.part)))
        else:
            merge(args.reports).write(args.output, encoding="utf-8", xml_declaration=True)
    except (AttributeError, OSError, ValueError, ET.ParseError) as error:
        return f"分不了或合不了：{error}"
    return 0


if __name__ == "__main__":
    sys.exit(main())

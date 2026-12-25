#!/usr/bin/env python3
"""不让 Workflow 里的 Agent 写错目录或自己往外发东西。由 .claude/settings.json 在每次调用工具前运行。

它们都从主目录启动，cd 也不会保留到下一条命令，漏写一次目录就会改到主目录。只管 Workflow 里的 Agent，
而且只在批次目录 .claude/worktrees/batch 存在时管。平时的对话和普通子 Agent 不受影响。

这是防手滑的，不是安全边界：写在脚本里的命令它看不见。
"""

import json
import os
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[1]
LANES = ROOT / ".claude" / "worktrees"
OPTION = r"(?:\s+-[cC]\s+\S+|\s+--?[\w-]+(?:=\S+)?)*"
CHANGES = re.compile(
    rf"\bgit{OPTION}\s+(?:add|am|apply|checkout|cherry-pick|clean|commit|merge|mv|pull|rebase|reset|restore|rm|stash|switch)\b"
    r"|\bcargo\s+(?!metadata|tree|--version)|\bnpm\s+(?:ci|i|install|run|test)\b|\bscripts/(?:precheck|lane)\.py\b|\bsed\s+-i")
SENDS = re.compile(
    rf"\bgit{OPTION}\s+push\b|\bgh\s+(?:pr|issue|release)\s+(?!view|list|diff|checks|status)\w+"
    r"|\bgh\s+api\b[^|;&\n]*(?:-X\s*|--method[= ])(?:POST|PUT|PATCH|DELETE)")
FOLDER = re.compile(r"""(?:^|[;&|(\n])\s*cd\s+("[^"]+"|'[^']+'|[^\s;&|)]+)""")
GIT_FOLDER = re.compile(r"""\s-C\s+("[^"]+"|'[^']+'|\S+)""")


def in_main(path):
    path = Path(os.path.normpath(path))
    return path.is_relative_to(ROOT) and not path.is_relative_to(ROOT / ".claude")


def folder_of(command, change, cwd):
    """Where the changing command runs: the last cd in front of it, then its own -C."""
    folder = Path(cwd)
    for step in FOLDER.finditer(command, 0, change.start()):
        folder /= os.path.expanduser(step[1].strip("\"'"))
    named = GIT_FOLDER.search(change[0])
    return folder / os.path.expanduser(named[1].strip("\"'")) if named else folder


def refusal(call):
    """The reason to refuse this tool call, or None."""
    if call.get("agent_type") != "workflow-subagent" or not (LANES / "batch").is_dir():
        return None
    given, cwd = call.get("tool_input", {}), call.get("cwd") or str(ROOT)
    if path := given.get("file_path") or given.get("notebook_path"):
        return f"{path} 在主目录里，不能改。写到你自己的工作树 {LANES}/lane-* 里，用绝对路径。" if in_main(Path(cwd, path)) else None
    command = given.get("command", "")
    if SENDS.search(command):
        return "推送、提 PR、改 issue 都由主对话来做。把结果交回去就行。"
    if any(in_main(folder_of(command, change, cwd)) for change in CHANGES.finditer(command)):
        return f"这条命令会改主目录 {ROOT}。cd 不会保留，每条命令都以 cd {LANES}/lane-* && 开头。"
    return None


if __name__ == "__main__":
    if reason := refusal(json.load(sys.stdin)):
        print(reason, file=sys.stderr)
        sys.exit(2)

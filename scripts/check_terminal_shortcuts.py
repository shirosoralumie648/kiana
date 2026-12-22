#!/usr/bin/env python3
"""Compare the shared Rust bindings with both columns in the Wiki key table."""

from collections import defaultdict
from pathlib import Path
import re
import sys


ROOT = Path(__file__).resolve().parent.parent
SOURCE = "crates/kiana-coding-agent/src/terminal_ui/shortcuts.rs"
WIKI = "docs/wiki/user/keybindings.md"
ROWS = {
    "Send": "发送",
    "CompleteOrQueue": "补全或排到下一轮",
    "Permissions": "临时切换权限档位",
    "Cancel": "停止本轮或返回",
    "ClearOrQuit": "清空或退出",
    "Conversations": "对话列表",
    "ToggleTools": "展开或收起工具输出",
    "PreviousTool": "浏览上一个工具块",
    "NextTool": "浏览下一个工具块",
    "Commands": "搜索命令",
    "History": "查找输入历史",
    "Stash": "暂存或取回草稿",
    "Pause": "暂停或继续队列",
}
KEY_NAMES = str.maketrans({"↑": "up", "↓": "down", "←": "left", "→": "right"})


def bindings(source):
    table = re.search(r"const CHAT:\s*&\[\(&str,\s*Action\)\]\s*=\s*&\[(.*?)\];", source, re.S)
    if not table:
        raise ValueError(f"{SOURCE}: 找不到 CHAT 绑定表")
    pairs = re.findall(r'\(\s*"([^"]+)"\s*,\s*(\w+)\s*\)', table[1])
    result = defaultdict(set)
    for key, action in pairs:
        result[action].add(key)
    return result


def wiki_rows(wiki):
    rows = {}
    for line in wiki.splitlines():
        if not line.startswith("|"):
            continue
        label, agent, work = (cell.strip() for cell in line.strip("|").split("|"))
        if label in rows:
            raise ValueError(f"{WIKI}: 重复的快捷键行 {label}")
        if work.startswith("同左"):
            work = agent + work.removeprefix("同左")
        rows[label] = (agent, work)
    return rows


def wiki_keys(cell):
    keys = {
        key.casefold().translate(KEY_NAMES) for key in re.findall(r"`([^`]+)`", cell)
    }
    if "esc" in keys:
        keys.remove("esc")
        keys.add("escape")
    return keys


def main():
    try:
        source = bindings((ROOT / SOURCE).read_text(encoding="utf-8"))
        rows = wiki_rows((ROOT / WIKI).read_text(encoding="utf-8"))
    except (OSError, ValueError) as error:
        print(error, file=sys.stderr)
        return 1
    errors = []
    for action in sorted(source.keys() ^ ROWS.keys()):
        errors.append(f"{SOURCE}: {action} 必须同时出现在 CHAT 和 Wiki 行对照中")
    for action in sorted(source.keys() & ROWS.keys()):
        label = ROWS[action]
        if label not in rows:
            errors.append(f"{WIKI}: 缺少快捷键行 {label}")
            continue
        for view, cell in zip(("Agent", "Work"), rows[label], strict=True):
            actual = wiki_keys(cell)
            expected = source[action]
            if actual != expected:
                errors.append(
                    f"{WIKI}: {label} ({view}) 写的是 {sorted(actual)}，"
                    f"源码是 {sorted(expected)}"
                )
    if errors:
        print("\n".join(errors), file=sys.stderr)
        return 1
    print(f"{WIKI}: {len(source)} 项共享快捷键与 Rust 绑定一致")
    return 0


if __name__ == "__main__":
    sys.exit(main())

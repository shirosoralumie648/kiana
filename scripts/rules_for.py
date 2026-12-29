#!/usr/bin/env python3
"""只列出和这次改动有关的决定、规则、教训和检查。

用法：
  python3 scripts/rules_for.py crates/kiana-config/src/settings/env_registry.rs
  python3 scripts/rules_for.py            不写文件，就看当前改动

输出不超过 2 KB，派活给别的 Agent 时可以整段带上。
"""

import argparse
import re
import sys

import devloop
import precheck

LIMIT = 2000
# Rules for everything say nothing about this change. AGENTS.md already carries them.
GENERAL = "**"
# Rules pointing to rust-style.md are pinned in brief output so broad globs never drop them.
STYLE_DOC = "](rust-style.md)"
LINK_TAIL = re.compile(r"（\[细则\]\([^)]+\)）$")


def breadth(files, patterns):
    """Narrow patterns first: a concrete directory or file beats a broad subtree."""
    hit = [p for p in patterns if any(devloop.matches(f, [p]) for f in files)]
    return min((-len(p.split("*")[0].rstrip("*")), -len(p.replace("*", "")), p) for p in hit) if hit else None


def relevant(files, items):
    found = []
    for item in items:
        rank = breadth(files, item.paths) if GENERAL not in item.paths else None
        if rank:
            found.append((rank, item))
    return [item for _, item in sorted(found, key=lambda pair: (pair[0], pair[1].id))]


def plain(text):
    return re.sub(r"\[([^\]]+)\]\([^)]*\)", r"\1", text)


def fit(sections, limit=LIMIT, pinned=()):
    """Drop unpinned lines, most lines first, and say how many were left out."""
    sections = [(title, list(lines)) for title, lines in sections if lines]

    def is_pinned(line):
        return any(line.startswith(f"- {p} ") for p in pinned)

    dropped = 0

    def render():
        text = "\n".join(f"{title}\n" + "\n".join(lines) for title, lines in sections if lines)
        return text + (f"\n（还有 {dropped} 条范围更宽的没列，见 docs/wiki/maintainer/rules.md）" if dropped else "")

    while len(render().encode("utf-8")) > limit:
        droppable = [(sum(1 for line in lines if not is_pinned(line)), i)
                     for i, (_, lines) in enumerate(sections)]
        droppable = [(n, i) for n, i in droppable if n]
        if not droppable:
            break
        room = [(n, i) for n, i in droppable if n > 1]
        lines = sections[max(room or droppable, key=lambda pair: (pair[0], -pair[1]))[1]][1]
        lines.pop(max(i for i, line in enumerate(lines) if not is_pinned(line)))
        dropped += 1
    return render()


def is_style(r):
    return STYLE_DOC in r.text


def rule_line(r):
    if is_style(r):
        return f"- {r.id} {re.sub(LINK_TAIL, '', r.text)}"
    return f"- {r.id} {r.text}" + ("（没有自动检查，自己核对）" if devloop.BY_HAND in r.guards else "")


def brief(files, root=devloop.ROOT):
    lessons = [lesson for lesson in devloop.read_lessons(root) if lesson.active]
    rules = relevant(files, devloop.read_rules(root))
    styled = [r for r in rules if is_style(r)]
    rule_title = "规则（Rust 写法靠人看，细则见 docs/wiki/maintainer/rust-style.md）：" if styled else "规则："
    checks = precheck.plan(files, devloop.read_checks(root))
    slow = [item["name"] for item, _ in checks if item["tier"] == precheck.COMPILE]
    return fit([
        ("决定（冲突时先问用户）：", [f"- {d.id} {d.text}（{plain(d.source)}）" for d in relevant(files, devloop.read_decisions(root))]),
        (rule_title, [rule_line(r) for r in rules]),
        ("教训：", [f"- {hit.id} {hit.rule}。{hit.fields['原因']}" for hit in relevant(files, lessons)]),
        ("收工前：", [f"- python3 scripts/precheck.py（{len(checks)} 项" + (f"，要编译：{'、'.join(slow)}" if slow else "") + "）"]
         if checks else []),
    ], pinned=[r.id for r in styled])


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("files", nargs="*")
    files = parser.parse_args().files or devloop.changed_files()
    print(brief([f.removeprefix("./") for f in files]) or "没有专门的规则。通用的在 AGENTS.md。")
    return 0


if __name__ == "__main__":
    sys.exit(main())

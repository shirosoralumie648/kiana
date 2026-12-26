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


def fit(sections, limit=LIMIT):
    """Drop the broadest entries first, and say how many were left out."""
    sections = [(title, list(lines)) for title, lines in sections if lines]
    dropped = 0

    def render():
        text = "\n".join(f"{title}\n" + "\n".join(lines) for title, lines in sections if lines)
        return text + (f"\n（还有 {dropped} 条范围更宽的没列，见 docs/wiki/maintainer/rules.md）" if dropped else "")

    while len(render().encode("utf-8")) > limit:
        candidates = [s for s in sections if s[1]]
        if not candidates:
            break
        room = [s for s in candidates if len(s[1]) > 1]
        longest = max(room or candidates, key=lambda s: len(s[1]))
        longest[1].pop()
        dropped += 1
    return render()


def brief(files, root=devloop.ROOT):
    lessons = [l for l in devloop.read_lessons(root) if l.active]
    checks = precheck.plan(files, devloop.read_checks(root))
    slow = [item["name"] for item, _ in checks if item["tier"] == precheck.COMPILE]
    return fit([
        ("决定（冲突时先问用户）：", [f"- {d.id} {d.text}（{plain(d.source)}）" for d in relevant(files, devloop.read_decisions(root))]),
        ("规则：", [f"- {r.id} {r.text}" + ("（没有自动检查，自己核对）" if devloop.BY_HAND in r.guards else "")
                  for r in relevant(files, devloop.read_rules(root))]),
        ("教训：", [f"- {l.id} {l.rule}。{l.fields['原因']}" for l in relevant(files, lessons)]),
        ("收工前：", [f"- python3 scripts/precheck.py（{len(checks)} 项" + (f"，要编译：{'、'.join(slow)}" if slow else "") + "）"]
         if checks else []),
    ])


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("files", nargs="*")
    files = parser.parse_args().files or devloop.changed_files()
    print(brief([f.removeprefix("./") for f in files]) or "没有专门的规则。通用的在 AGENTS.md。")
    return 0


if __name__ == "__main__":
    sys.exit(main())

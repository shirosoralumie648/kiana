#!/usr/bin/env python3
"""纯移动校验：比较原 agent_session.rs 与新 agent_session/ 目录的非空行多重集。

允许的差异：
- 新增 `use ...;`（含多行 use 块的续行）、`mod x;`、`pub use` / `pub(crate) use`；
- 新增 `//!` 模块文档行；
- 可见性：比较前把 `pub(super) ` / `pub(crate) ` / `pub(in crate::agent_session) ` 去掉。
其他差异全部列出。
用法：verify_move.py <orig.rs> <new_dir_or_file>...
"""
import re
import sys
from collections import Counter
from pathlib import Path

VIS = re.compile(r"\bpub\((?:super|crate|in [\w:]+)\)\s+")


def norm(line: str) -> str:
    return VIS.sub("", line.strip())


def lines_of(paths):
    out = []
    for p in paths:
        p = Path(p)
        files = sorted(p.rglob("*.rs")) if p.is_dir() else [p]
        for f in files:
            for raw in f.read_text().splitlines():
                s = raw.strip()
                if s:
                    out.append((norm(raw), f.name))
    return out


def main():
    orig = Counter(n for n, _ in lines_of([sys.argv[1]]))
    new_list = lines_of(sys.argv[2:])
    new = Counter(n for n, _ in new_list)
    missing = orig - new
    extra = new - orig
    allowed, suspicious = Counter(), Counter()
    for line, c in extra.items():
        if (
            line.startswith("//!")
            or line.startswith("use ")
            or line.startswith("mod ")
            or line.startswith("pub use ")
            or line.startswith("pub mod ")
            or re.fullmatch(r"[\w:{}*, ]+[,;]?|\};?|\}", line)
        ):
            allowed[line] += c
        else:
            suspicious[line] += c
    print(f"orig lines={sum(orig.values())} new lines={sum(new.values())}")
    print(f"missing from new: {sum(missing.values())}")
    for line, c in missing.most_common(80):
        print(f"  -[{c}] {line[:160]}")
    print(f"extra allowed (use/mod/doc): {sum(allowed.values())}")
    print(f"extra suspicious: {sum(suspicious.values())}")
    for line, c in suspicious.most_common(80):
        print(f"  +[{c}] {line[:160]}")
    sys.exit(1 if missing or suspicious else 0)


if __name__ == "__main__":
    main()

#!/usr/bin/env python3
"""检查 crates 里的 #[ignore] 都写明了原因。

被跳过的测试要让人看得出为什么跳过、谁在跑它。裸 `#[ignore]`、空字符串或非字符串原因都算
没写；宏模板 `#[ignore = $ignore]` 由调用点决定原因，放行。注释和字符串里的假属性不算。

用法：
  python3 scripts/check_ignore_reasons.py
  python3 scripts/check_ignore_reasons.py --root /path/to/repo
"""

import argparse
from pathlib import Path
import re
import sys

import rust_lex

DEFAULT_ROOT = Path(__file__).resolve().parent.parent
IGNORE_ATTR = re.compile(r"#\[\s*ignore(?![A-Za-z0-9_])")
SKIP_TOKENS = ("line", "block")


def skip_space_and_comments(source, tokens, position):
    """跳过空白和注释，返回下一个代码字符的位置。"""
    while True:
        while position < len(source) and source[position].isspace():
            position += 1
        token = tokens.get(position)
        if token is not None and token.kind in SKIP_TOKENS:
            position = token.end
            continue
        return position


def check_source(source):
    """返回 [(行号, 问题)]；没有问题时为空。"""
    masked, tokens = rust_lex.lex_rust(source)
    by_start = {token.start: token for token in tokens}
    problems = []
    for match in IGNORE_ATTR.finditer(masked):
        line = source.count("\n", 0, match.start()) + 1
        position = skip_space_and_comments(source, by_start, match.end())
        if position >= len(source) or source[position] == "]":
            problems.append((line, "裸 #[ignore] 没写原因"))
            continue
        if source[position] != "=":
            problems.append((line, '#[ignore] 要写成 #[ignore = "原因"]'))
            continue
        position = skip_space_and_comments(source, by_start, position + 1)
        if position < len(source) and source[position] == "$":
            # macro_rules! 模板：`#[ignore = $ignore]`，原因在宏调用点给。
            continue
        token = by_start.get(position)
        if token is None or token.kind not in ("string", "raw"):
            problems.append((line, "#[ignore = ...] 的原因必须是字符串字面量"))
            continue
        if not token.value.strip():
            problems.append((line, "#[ignore = ...] 的原因不能为空"))
    return problems


def scan(root):
    """扫描 root/crates 下所有 .rs 文件；third_party/codex 不是我们的代码，不扫。"""
    root = Path(root)
    found = []
    crates = root / "crates"
    if not crates.is_dir():
        return found
    for path in sorted(crates.rglob("*.rs")):
        relative = path.relative_to(root)
        if "third_party" in relative.parts and "codex" in relative.parts:
            continue
        source = path.read_text(encoding="utf-8")
        for line, problem in check_source(source):
            found.append((relative.as_posix(), line, problem))
    return found


def main(argv=None):
    parser = argparse.ArgumentParser(description=(__doc__ or "").partition("\n")[0])
    parser.add_argument("--root", type=Path, default=DEFAULT_ROOT)
    args = parser.parse_args(argv)
    problems = scan(args.root)
    if problems:
        print(f"有 {len(problems)} 处 #[ignore] 没写清原因：")
        for path, line, problem in problems:
            print(f"- {path}:{line}：{problem}")
        print('写成 #[ignore = "为什么跳过、谁在跑它"]，能接上环境跑的就去掉 #[ignore]。')
        return 1
    print("所有 #[ignore] 都写明了原因。")
    return 0


if __name__ == "__main__":
    sys.exit(main())

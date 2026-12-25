#!/usr/bin/env python3
"""把教训里的例子重放一遍：在当时出错的提交上跑守住它的检查，应该照样失败。

例子写成：- 例子：`提交` 上跑 `命令`，报 `输出里的一段字`
命令只认 python3 scripts/… 和 rustfmt，在那个提交的副本里跑，脚本用现在这一份。
没有命令的例子要靠模型重放，步骤见 docs/wiki/maintainer/daily-review.md。
"""

import argparse
import io
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tarfile
import tempfile

import devloop

CAUGHT, MISSED, BY_TEST, BY_MODEL, UNREAD = "照样拦住", "没拦住", "有测试守着", "要靠模型重放", "没法重放"
# Only the parts a check may read. The whole tree would take much longer to unpack.
PARTS = ("crates", "schemas")


def parts(lesson):
    """(commit, command, expected output) from the example. Command is None when a model has to replay it."""
    codes = lesson.codes("例子")
    command = next((c for c in codes if c.startswith(("python3 scripts/", "rustfmt "))), None)
    return (codes[0] if codes else None), command, (codes[-1] if len(codes) > 2 else None)


def unpack(commit, target, root):
    done = subprocess.run(["git", "archive", commit, *PARTS], cwd=root, capture_output=True, check=False)
    if done.returncode:
        return False
    with tarfile.open(fileobj=io.BytesIO(done.stdout)) as archive:
        archive.extractall(target, filter="data")
    return True


def replay(lesson, root=devloop.ROOT):
    commit, command, expected = parts(lesson)
    if not command:
        tests = [c for c in lesson.codes("例子") if c.startswith("scripts/test_")]
        if tests:
            return BY_TEST, "、".join(tests)
        return BY_MODEL, lesson.fields.get("例子", "")
    words = shlex.split(command)
    if words[0] == "python3":
        words = [sys.executable, "-B", str(root / words[1]), *words[2:]]
    elif not shutil.which(words[0]):
        return UNREAD, f"这台机器没有 {words[0]}"
    with tempfile.TemporaryDirectory() as folder:
        if not unpack(commit, Path(folder), root):
            return UNREAD, f"取不到提交 {commit}"
        done = subprocess.run(words, cwd=folder, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                              encoding="utf-8", errors="replace", timeout=120, check=False)
    if done.returncode and expected in done.stdout:
        return CAUGHT, f"{commit}：{expected}"
    return MISSED, f"{commit} 上没有报 {expected}"


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("ids", nargs="*", help="只重放这几条")
    wanted = parser.parse_args().ids
    missed = False
    for lesson in devloop.read_lessons():
        if wanted and lesson.id not in wanted:
            continue
        state, detail = replay(lesson)
        missed |= state == MISSED
        print(f"{lesson.id}：{state}。{detail}")
    return missed


if __name__ == "__main__":
    sys.exit(main())

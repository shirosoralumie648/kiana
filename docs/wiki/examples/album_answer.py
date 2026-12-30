"""Project-local example for a README containing one 'Album number: 01234' line.

Read-only use: pipe 'kiana work result ID' to 'python3 -I -B album_answer.py ID'.
File delivery: run 'pytest-3 -p no:cacheprovider -q album_answer.py' in the project.
"""
import json
from pathlib import Path
import re
import sys


def local_text(name):
    path = Path(name)
    if path.is_symlink() or not path.is_file():
        raise ValueError("需要普通项目文件")
    with path.open("rb") as source:
        data = source.read(65537)
    if len(data) > 65536:
        raise ValueError("文件超过本例的读取上限")
    return data.decode("utf-8")


def album_number():
    matches = [line for line in local_text("README.md").splitlines() if line.startswith("Album number:")]
    match = re.fullmatch(r"Album number: ([0-9]{1,64})", matches[0]) if len(matches) == 1 else None
    if not match:
        raise ValueError("没有唯一、格式正确的相册编号")
    return match.group(1)


def test_answer():
    """Require a single string field and preserve leading zeros and duplicate keys."""
    pairs = json.loads(local_text("answer.json"), object_pairs_hook=list)
    if pairs != [("id", album_number())]:
        raise AssertionError("answer.json 必须只含一个 id 字符串，并与项目说明一致")


def check_reply():
    if len(sys.argv) != 2 or not sys.argv[1]:
        print("请传入派工编号并从标准输入提供 work result 的 JSON。", file=sys.stderr)
        return 2
    try:
        data = sys.stdin.buffer.read(65537)
        if len(data) > 65536:
            raise ValueError()
        reply = json.loads(data)
        if (not isinstance(reply, dict) or reply.get("id") != sys.argv[1] or reply.get("project") != "gallery"
                or reply.get("accepted", True) is not True
                or reply.get("truncated") is not False or not isinstance(reply.get("text"), str)):
            raise ValueError()
        expected = album_number()
    except (OSError, ValueError, RecursionError):
        print("无法核对项目说明或派工答复。", file=sys.stderr)
        return 2
    print("项目说明中的当前编号为", expected)
    if reply["text"].strip() != expected:
        print("执行者没有按要求只答这个编号。", file=sys.stderr)
        return 1
    print("执行者答复与项目说明一致。")
    return 0


if __name__ == "__main__":
    sys.exit(check_reply())

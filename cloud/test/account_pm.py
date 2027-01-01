"""Smoke-test the account desk in a fresh terminal, including navigation."""
from cli_pty import check

def work(command, expect):
    expect("已验收", "\x1bOQ")
    expect("Enter 发送", "\x1bOP")
    reply = command("现在进度怎么样", "状态数）。")
    # A terminal may wrap the reply. Check all three counts and the overlap note.
    expected = "正在执行 0 张；尚未开始（排队或等待接单）0 张；需要你处理 0 张（可能已计入上面的状态数）。"
    if "".join(expected.split()) not in "".join(reply.split()):
        raise AssertionError("missing progress counts or overlap note")
    return reply

check(work, entry=("work", "desk", "--model", "custom/local"), title="个人管家 · 多设备")

"""Smoke-test the account desk in a fresh terminal, including navigation."""
from cli_pty import check

def work(command, expect):
    expect("已验收", "\x1bOQ")
    expect("Enter 发送", "\x1bOP")
    return command("现在进度怎么样", "张工单进行中")

check(work, entry=("work", "desk", "--model", "custom/local"), title="个人管家 · 多设备")
